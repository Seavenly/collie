use crate::ui::ActionAvailability;
use collie::{
    hq::{Provider, ReviewDepth},
    worker::Connection,
};
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, auto_grow, col, el, row, text, text_input};

use super::repositories;
use crate::ui::{
    controls::{self, target_size},
    type_scale,
};
use crate::{
    State, theme,
    ui::{
        chrome_button, color, divider, font, form_field, form_overlay, label, primary_button,
        with_availability,
    },
};

fn glyph(path: &str, ink: theme::Role) -> El {
    rune::canvas(rune::Shape::new().stroke_svg(path, 1.5, rune::LineCap::Round, color(ink)))
        .size(16., 16.)
        .shrink_by(0.)
        .a11y_hidden()
}

// 24-unit paths from Lobe Icons (claude-color.svg and openai.svg).
// https://github.com/lobehub/lobe-icons/tree/master/packages/static-svg/icons
fn provider_icon(provider: Option<Provider>, selected: bool) -> El {
    let ink = if selected { theme::TEXT } else { theme::MUTED };
    let shape = rune::Shape::new().view_box(24., 24.);
    let logo = match provider {
        Some(Provider::Claude) => shape.fill_svg(
            include_str!("../../assets/providers/claude.path"),
            color(ink),
        ),
        Some(Provider::Codex) => shape.fill_svg_with(
            include_str!("../../assets/providers/openai.path"),
            rune::FillRule::EvenOdd,
            color(ink),
        ),
        None => return glyph("M2 3L7 8L2 13 M8 13H14", ink),
    };
    rune::canvas(logo)
        .size(16., 16.)
        .shrink_by(0.)
        .a11y_hidden()
}

const FOLDER: &str =
    "M1.5 4Q1.5 3 2.5 3H6L8 5H13.5Q14.5 5 14.5 6V12Q14.5 13 13.5 13H2.5Q1.5 13 1.5 12Z";
const SWITCH: &str = "M2 5H14L11 2 M14 11H2L5 14";

const FIELDS: &str = "launch-fields";
const PROMPT: &str = "launch-prompt";
const PROMPT_SCROLL: &str = "launch-prompt-scroll";
const PROMPT_REGION: &str = "launch-prompt-region";
const ERROR_REGION: &str = "launch-error";

/// What the chosen review does, under its options. Claude's reviews run the review-flow
/// skill; Codex's, and a walkthrough, are a prompt. None posts to GitHub.
fn depth_summary(provider: Provider, depth: ReviewDepth) -> &'static str {
    match (provider, depth) {
        (_, ReviewDepth::Walkthrough) => {
            "Summarizes the changes and their intent, notes risks, then waits for your questions."
        }
        (Provider::Claude, ReviewDepth::Quick) => {
            "Runs /review-flow --depth quick: one reviewer for criticals and importants, audited by Codex."
        }
        (Provider::Claude, ReviewDepth::Detailed) => {
            "Runs /review-flow: parallel reviewers, a verifier and a Codex cross-check, with an overview page. Takes longer."
        }
        (Provider::Codex, ReviewDepth::Quick) => {
            "Looks for consequential correctness risks in the changed code and its callers, findings first."
        }
        (Provider::Codex, ReviewDepth::Detailed) => {
            "Reads the changed files, their callers and tests, then findings, open questions and what it couldn't verify."
        }
        (_, ReviewDepth::Feedback) => {
            "Drafts a reply or change for each unresolved request, and waits for you to choose what to apply."
        }
    }
}

pub(crate) fn reveal_error(tx: &mut Tx) {
    tx.scroll_into_view_in(FIELDS, ERROR_REGION);
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.launch.discard_focus.is_some() {
        return false;
    }
    let mods = event.mods;
    if s.launch.review.is_none()
        && mods.ctrl
        && !mods.shift
        && !mods.alt
        && !mods.logo
        && (!cfg!(target_os = "macos") || !mods.cmd)
        && (event.is_command('t')
            || tx.key_base() == Some('t')
            || matches!(&event.key, Key::Text(text) if matches!(text.as_str(), "t" | "\x14")))
    {
        if !tx.key_repeat() {
            set_shell(s, !s.launch.shell, tx);
        }
        return true;
    }
    if event.mods.cmd && !event.mods.alt && matches!(event.key, Key::Enter) {
        if !tx.key_repeat() {
            s.submit_launch(tx);
        }
        return true;
    }
    false
}

fn set_shell(s: &mut State, shell: bool, tx: &mut Tx) {
    if !s.launch.pending && s.launch.shell != shell {
        s.launch.shell = shell;
        apply_agent_default(s);
        s.launch.error = None;
        s.focus_launch_input(tx);
    }
}

fn name_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.launch.split.is_some() && super::leader::consume_text_repeat(s, event, tx, b'A') {
        return true;
    }
    if event.mods == Default::default() {
        match event.key {
            Key::Up => tx.focus("launch-cwd", false),
            Key::Down => tx.focus("launch-prompt", false),
            Key::Enter => {
                if !tx.key_repeat() {
                    s.submit_launch(tx);
                }
            }
            _ => return key(s, event, tx),
        }
        return true;
    }
    key(s, event, tx)
}

fn directory_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods == Default::default() && matches!(event.key, Key::Enter) {
        if s.launch.shell {
            if !tx.key_repeat() {
                s.submit_launch(tx);
            }
        } else {
            s.focus_launch_input(tx);
        }
        return true;
    }
    key(s, event, tx)
}

fn prompt_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods == Default::default() && matches!(event.key, Key::Enter) {
        s.launch.prompt.insert("\n");
        tx.scroll_into_view_in(FIELDS, PROMPT_REGION);
        return true;
    }
    key(s, event, tx)
}

// A system swipe can dismiss the whole form after the IME has gone away.
// Keep the draft in its existing owner until the user explicitly discards it.
fn dismiss(s: &mut State, tx: &mut Tx) {
    if crate::system_back::in_progress()
        && !s.launch.pending
        && (!s.launch.prompt.text.is_empty() || !s.launch.title.text.is_empty())
    {
        let fallback = if s.launch.shell { "launch-cwd" } else { PROMPT };
        s.launch.discard_focus = Some(tx.focused().unwrap_or(fallback).to_owned());
        tx.focus_when_shown("launch-keep", true);
    } else {
        s.cancel_launch(tx);
    }
}

fn keep_draft(s: &mut State, tx: &mut Tx) {
    if let Some(key) = s.launch.discard_focus.take() {
        tx.focus_when_shown(&key, false);
    }
}

fn discard_dialog(bounds: [f32; 4]) -> El {
    let title = "Discard draft?";
    form_overlay("launch-overlay", bounds).padding(6.0).child(
        crate::ui::controls::dialog("launch-confirm", title, theme::CHROME)
            .modal_tx(true, keep_draft)
            .w_full()
            .max_w(320.0)
            .padding(8.0)
            .gap(10.0)
            .child(
                text(title)
                    .font(font(16.0, 650.0))
                    .color(color(theme::TEXT)),
            )
            .child(
                row()
                    .w_full()
                    .gap(4.0)
                    .child(
                        chrome_button("launch-keep", "Keep editing", false, keep_draft)
                            .grow(1.0)
                            .px(4.0)
                            .h(44.0),
                    )
                    .child(
                        crate::ui::danger_button("launch-discard", "Discard", State::cancel_launch)
                            .px(8.0)
                            .h(44.0),
                    ),
            ),
    )
}

fn choose_server(s: &mut State, id: &str, tx: &mut Tx) {
    if s.launch.pending || s.launch.server == id || s.launch.split.is_some()
        || s.launch.review.is_some() || s.launch.from_triage {
        return;
    }
    if let Err(err) = crate::servers::activate(s, id) {
        s.launch.show_error(err.to_string(), tx);
        return;
    }
    // A directory, split or session inherited from another machine is unsafe here.
    s.launch.server = id.to_owned();
    s.launch.session = None;
    s.launch.explicit_space = false;
    s.launch.use_default_space = true;
    s.launch.new_session = true;
    s.launch.repo = None;
    s.launch.cwd = rune::TextEdit::new("");
    s.launch.error = None;
    crate::servers::sync_readers(s);
    apply_agent_default(s);
}

fn destination(s: &State, touch: bool, width: f32) -> El {
    let draft = &s.launch;
    let fixed = draft.split.is_some() || draft.review.is_some() || draft.from_triage;
    let mut picker = if fixed {
        row().items_center().role("group").label("Destination server")
    } else {
        controls::segmented_group("Destination server").self_start().flex_wrap().max_w(width)
    };
    for server in crate::servers::list(s) {
        let id = server.id;
        let selected = draft.server == id;
        if (fixed || !server.enabled) && !selected {
            continue;
        }
        let style = crate::servers::style(s, Some(&id));
        let host = if fixed {
            row().items_center()
        } else {
            let key = format!("launch-server/{id}");
            controls::segment("launch-server", &key, "", selected, touch, move |s, tx| choose_server(s, &id, tx))
                .label(&server.name)
                .disable_action_if(draft.pending || !server.enabled)
        };
        picker = picker.child(
            host.max_w((width - 4.).min(250.))
                .child(crate::connection_ui::device_label(&server.name, style))
                .help(&server.name),
        );
    }
    picker
}

// The combined snapshot can change after focus_server returns. Read the
// destination host's live spaces instead of caching the old host's target.
fn launch_spaces(s: &State) -> impl Iterator<Item = &super::Session> {
    let draft = &s.launch;
    s.snapshot.sessions.iter().filter(move |space| {
        if crate::server_id::server_of(&space.session_id) != draft.server {
            return false;
        }
        if draft.review.is_some() || draft.from_triage || draft.split.is_some() {
            return draft.session.as_ref() == Some(&space.session_id);
        }
        space.blocks.is_empty() || space.blocks.iter().any(|block| {
            block.terminal() && !s.review.parked_review_terminals().any(|target| {
                target.session == space.session_id && target.block == block.block_id
            })
        })
    })
}

pub(crate) fn apply_space_filter(s: &mut State, tx: &mut Tx) {
    let Some(id) = s.command.single_space().map(str::to_owned) else {
        s.launch.use_default_space = true;
        apply_agent_default(s);
        return;
    };
    let server = crate::server_id::server_of(&id);
    if !s.snapshot.sessions.iter().any(|space| space.session_id == id) { return; }
    if s.launch.server != server {
        choose_server(s, server, tx);
        if s.launch.server != server { return; }
    }
    if launch_spaces(s).any(|space| space.session_id == id) {
        s.launch.session = Some(id);
        s.launch.new_session = false;
        s.launch.explicit_space = true;
    }
}

// The catalog and host default can arrive in either order while the form
// is open. Never retarget a contextual launch or an explicit choice.
pub(super) fn apply_agent_default(s: &mut State) {
    let draft = &s.launch;
    if !draft.open || !draft.use_default_space || draft.pending || draft.shell || draft.explicit_space {
        return;
    }
    let prefs = s.command.navigation();
    let Some(id) = prefs.default_spaces.get(&draft.server) else { return };
    if (prefs.explicit_defaults.contains(&draft.server) || s.attention.default_spaces.contains(id))
        && launch_spaces(s).any(|space| space.session_id == *id)
    {
        s.launch.session = Some(id.clone());
        s.launch.new_session = false;
        s.launch.explicit_space = true;
    }
}

fn choose_space(s: &mut State, tx: &mut Tx) {
    if s.launch.pending {
        return;
    }
    if s.launch.review.is_some() || s.launch.from_triage {
        s.launch.new_session = !s.launch.new_session;
        return;
    }
    let spaces: Vec<_> = launch_spaces(s).collect();
    let current = s.launch.session.as_deref().filter(|_| !s.launch.new_session);
    if spaces.len() <= 1 {
        let target = spaces.first()
            .filter(|_| current.is_none())
            .map(|space| space.session_id.clone());
        s.launch.explicit_space = true;
        s.launch.new_session = target.is_none();
        s.launch.session = target;
        return;
    }
    let options = std::iter::once(("new".to_owned(), "New space".to_owned()))
        .chain(spaces.iter().enumerate().map(|(index, space)| {
            let name = if space.label.is_empty() {
                format!("Space {}", index + 1)
            } else {
                space.label.clone()
            };
            (format!("space/{}", space.session_id), name)
        }));
    let selected = current.map_or_else(|| "new".to_owned(), |id| format!("space/{id}"));
    let menu = rune::PopupMenu::picker(options, &selected);
    let host = s.launch.server.clone();
    tx.popup_menu(menu, "launch-destination", move |s: &mut State, item, _| {
        if !s.launch.open || s.launch.pending || s.launch.server != host {
            return;
        }
        let target = match item {
            Some("new") => None,
            Some(item) => {
                let Some(id) = item.strip_prefix("space/") else { return };
                if !launch_spaces(s).any(|space| space.session_id == id) {
                    return;
                }
                Some(id.to_owned())
            }
            None => return,
        };
        s.launch.explicit_space = true;
        s.launch.new_session = target.is_none();
        s.launch.session = target;
    });
}

/// Button presses and keyboard shortcuts must agree about the destination.
pub(crate) fn unavailable(s: &State) -> Option<&'static str> {
    let draft = &s.launch;
    if draft.shell {
        if draft.server != crate::servers::active(s) {
            return Some("Select server");
        }
        if !matches!(s.snapshot.connection, Connection::Online(_)) {
            return Some("Rex offline");
        }
    } else if !s.hq_worker.as_ref().is_some_and(|h| h.has_server(&draft.server)) {
        return Some("Needs server");
    }
    None
}

pub(crate) fn view(
    s: &State,
    bounds @ [_, _, width, window_height]: [f32; 4],
    touch: bool,
) -> Option<El> {
    let draft = &s.launch;
    if !draft.open {
        return None;
    }
    if draft.discard_focus.is_some() {
        return Some(discard_dialog(bounds));
    }
    let choice_height = target_size(touch, 28.0);
    let field_height = target_size(touch, 34.0);
    let short = touch && window_height < 240.0;
    let narrow = width < 300.0;
    let inset = if short || narrow { 6.0 } else { 12.0 };
    // At 125% with a tall keyboard the viewport can be only 144 points high.
    // Give the focused field a full touch target before reserving outer space.
    let vertical_inset = if short { 4. } else { inset };
    let header_height = if short { 32.0 } else { 44.0 };
    let content_pad = if narrow { 8.0 } else { 16.0 };
    let actions_height = controls::action_row_height(touch, 30., short);
    let field_space = (window_height - header_height - actions_height - 2.0 * vertical_inset - 4.0)
        .max(if touch { 0.0 } else { 80.0 });
    let heading = if draft.split.is_some() {
        if draft.shell {
            "New terminal in split"
        } else {
            "New task in split"
        }
    } else if draft.review.is_some() {
        "Review agent"
    } else if draft.shell {
        "New terminal"
    } else {
        "New task"
    };
    let mut providers = controls::segmented_group(if draft.review.is_some() {
        "Agent provider"
    } else {
        "Terminal type"
    });
    for (provider, key) in [
        (Some(Provider::Claude), "choose-claude"),
        (Some(Provider::Codex), "choose-codex"),
        (None, "choose-shell"),
    ] {
        if provider.is_none() && draft.review.is_some() {
            continue;
        }
        let title = provider.map_or("Shell", |p| p.name());
        let selected = provider == (!draft.shell).then_some(draft.provider);
        let choice = controls::segment("launch-provider", key, "", selected, touch, move |s, tx| {
            if !s.launch.pending {
                if let Some(provider) = provider {
                    s.launch.provider = provider;
                }
                set_shell(s, provider.is_none(), tx);
            }
        })
        .label(title)
        .px(if narrow { 4. } else { 9. })
        .disable_action_if(draft.pending)
        .children((!narrow).then(|| provider_icon(provider, selected)))
        .child(
            text(title)
                .font(type_scale::control())
                .color(color(theme::TEXT)),
        );
        providers = providers.child(if provider.is_none() {
            choice.shortcut_hint("Ctrl-T")
        } else {
            choice
        });
    }
    let mut choices = row()
        .w_full()
        .items_center()
        .flex_wrap()
        .gap(6.0)
        .child(providers);
    let space_width = (width - 2.0 * (inset + content_pad)).clamp(0.0, 225.0);
    // A server with no existing spaces replaces the picker with a label.
    // Give both the same slot so wrapping cannot recenter the dialog mid-slide.
    let space_slot = |item: El| {
        if crate::servers::multiple(s) && draft.review.is_none() && !draft.from_triage {
            row().min_w(space_width).grow(1.).h(choice_height).items_center().justify_end().child(item)
        } else {
            item
        }
    };
    let new_destination = if draft.reuse_review {
        "Project space"
    } else {
        "New space"
    };
    if draft.split.is_some() {
        choices = choices
            .child(el().grow(1.0))
            .child(label("Right split").key("launch-split-destination"));
    } else if draft.session.is_some() || launch_spaces(s).next().is_some() {
        let new_space = draft.new_session || draft.session.is_none();
        let destination = if new_space {
            new_destination
        } else {
            launch_spaces(s)
                .find(|space| draft.session.as_ref() == Some(&space.session_id))
                .filter(|space| !space.label.is_empty())
                .map_or("Existing space", |space| space.label.as_str())
        };
        choices = choices.child(el().grow(1.0)).child(space_slot(
            chrome_button("launch-destination", "", new_space, choose_space)
            .h(choice_height)
            .gap(6.)
            .child(glyph(SWITCH, theme::MUTED))
            .child(
                text(destination)
                    .font(type_scale::control())
                    .color(color(theme::TEXT))
                    .min_w(0.)
                    .truncate()
                    .help_when_truncated(destination),
            )
            .label(format!("Space destination, {destination}"))
            .border(1.0, color(theme::BORDER))
            .checked(new_space)
            .disable_action_if(draft.pending)
            .max_w(space_width)
            .help("Choose an existing space on this server or create a new one"),
        ));
    } else {
        choices = choices.child(el().grow(1.0)).child(space_slot(label(new_destination)));
    }

    let cwd = form_field(&draft.cwd)
        .key("launch-cwd")
        .h(field_height)
        .min_w(0.0)
        .label("Working directory on Rex")
        .placeholder(
            if draft.review.is_some() {
                "Matching project checkout"
            } else {
                "Home directory"
            },
            color(crate::theme::MUTED),
        );
    let cwd = if draft.pending {
        cwd.disabled(true)
    } else {
        cwd.on_edit(|s: &mut State| &mut s.launch.cwd)
            .on_input_change(|s: &mut State, _| {
                if s.launch.shell && !s.launch.pending {
                    s.launch.error = None;
                }
            })
            .on_input_key(directory_key)
    };
    let choose =
        controls::secondary_button("launch-choose-repo", "", touch, repositories::for_launch)
            .h(field_height)
            .label("Choose repo…")
            .gap(6.)
            .child(glyph(FOLDER, theme::MUTED))
            .child(
                text("Choose repo…")
                    .font(type_scale::control())
                    .color(color(theme::TEXT)),
            )
            .disable_action_if(draft.pending);
    let directory = col()
        .gap(5.0)
        .child(label("Working directory on Rex"))
        .child(if narrow {
            col()
                .w_full()
                .gap(4.0)
                .child(cwd.w_full())
                .child(choose.w_full())
        } else {
            row()
                .gap(6.0)
                .items_center()
                .child(cwd.grow(1.0))
                .child(choose)
        });
    let name = form_field(&draft.title)
        .key("launch-name")
        .h(field_height)
        .w_full()
        .label("Task name")
        .placeholder("Optional", color(theme::MUTED));
    let name = if draft.pending {
        name.disabled(true)
    } else {
        name.on_edit(|s: &mut State| &mut s.launch.title)
            .on_input_key(name_key)
    };
    let name = col().gap(5.0).child(label("Task name")).child(name);
    let prompt = text_input(&draft.prompt, font(13.0, 450.0))
        .key(PROMPT)
        .w_full()
        .padding(8.0)
        .label("First message for the agent")
        .color(color(theme::TEXT))
        .placeholder("Optional", color(theme::MUTED));
    let prompt = if draft.pending {
        prompt.disabled(true)
    } else {
        prompt
            .on_edit(|s: &mut State| &mut s.launch.prompt)
            .on_input_change(|_: &mut State, tx| {
                tx.scroll_into_view_in(FIELDS, PROMPT_REGION);
            })
            .on_input_key(prompt_key)
    };
    // Keep the inner text scroller entirely inside the outer form. Otherwise
    // its caret can move behind the fixed action bar when the keyboard opens.
    let prompt_error = draft.prompt_error();
    let show_label = !touch || field_space >= 68.0 || prompt_error.is_some();
    // Leave room for the form insets on a short laptop at 125% scale.
    let editor = auto_grow(prompt, 4, if field_space < 420.0 { 10 } else { 12 });
    let editor = if field_space < 240.0 {
        let available = (field_space - if show_label { 24.0 } else { 0.0 }).max(1.0);
        editor.min_h(available.min(64.0)).max_h(available)
    } else {
        editor
    };
    let prompt = col()
        .key(PROMPT_REGION)
        .gap(5.0)
        .children(show_label.then(|| {
            if let Some(error) = &prompt_error {
                return label(error)
                    .key(ERROR_REGION)
                    .role("alert")
                    .color(color(theme::WORKING))
                    .wrap();
            }
            label(if draft.review.is_some() {
                "Additional instructions"
            } else {
                "First message"
            })
        }))
        .child(
            editor
                .key(PROMPT_SCROLL)
                .on_layout_tx(|s: &mut State, _, tx| {
                    if tx.focused() == Some(PROMPT)
                        && s.launch.prompt.focus == s.launch.prompt.text.len()
                    {
                        tx.scroll_to_bottom_instant(PROMPT_SCROLL);
                        tx.scroll_into_view_in(FIELDS, PROMPT_REGION);
                    }
                    tx.live_only();
                })
                .fill(color(theme::FIELD))
                .radius(4.0),
        );
    let mut fields = col()
        .w_full()
        .padding(content_pad)
        .gap(12.0);
    if crate::servers::multiple(s) {
        fields = fields.child(destination(s, touch, (width - 2. * inset).min(610.) - 2. * content_pad));
    }
    fields = fields.child(choices)
        .child(directory);
    if !draft.shell {
        fields = fields.child(name);
    }
    if let Some(review) = &draft.review {
        let mut mode = controls::segmented_group("Review depth").flex_wrap();
        for (depth, title, key) in [
            (
                ReviewDepth::Walkthrough,
                "Walkthrough",
                "review-walkthrough",
            ),
            (ReviewDepth::Quick, "Quick review", "review-quick"),
            (ReviewDepth::Detailed, "Detailed review", "review-detailed"),
            (ReviewDepth::Feedback, "Draft replies", "review-feedback"),
        ] {
            if depth == ReviewDepth::Feedback
                && draft.review_depth != depth
                && !s.review.has_new_feedback(review)
            {
                continue;
            }
            let selected = draft.review_depth == depth;
            mode = mode.child(
                controls::segment("review-depth", key, title, selected, touch, move |s, _| {
                    if !s.launch.pending {
                        s.launch.review_depth = depth;
                    }
                })
                .disable_action_if(draft.pending),
            );
        }
        fields = fields.child(
            col()
                .gap(6.0)
                .child(mode)
                .child(
                    label(depth_summary(draft.provider, draft.review_depth))
                        .key("review-depth-summary")
                        .wrap(),
                )
                .child(
                    row().child(
                        crate::ui::controls::setting_switch(
                            "launch-another-review",
                            "Use a separate agent",
                            !draft.reuse_review,
                            |s, _| {
                                if !s.launch.pending {
                                    s.launch.reuse_review = !s.launch.reuse_review;
                                }
                            },
                        )
                        .h(choice_height)
                        .help("Start a fresh agent even when a review session already exists")
                        .press_on_return()
                        .disable_action_if(draft.pending),
                    ),
                ),
        );
    }
    if !draft.shell {
        fields = fields.child(prompt);
    }
    if prompt_error.is_none() && let Some(error) = &draft.error {
        let mut problem = col().key(ERROR_REGION).gap(6.0).child(
            text(error)
                .role("alert")
                .font(font(12.0, 450.0))
                .wrap()
                .color(color(theme::WORKING)),
        );
        if let Some(url) = draft.review.as_deref().and_then(collie::review::pull_url) {
            problem = problem.child(
                row().child(
                    chrome_button(
                        "launch-open-review-github",
                        "Open PR on GitHub",
                        false,
                        move |s, tx| {
                            if let Err(error) = tx.open_url(&url) {
                                s.launch.show_error(error.to_string(), tx);
                            }
                        },
                    )
                    .h(choice_height)
                    .press_on_return(),
                ),
            );
        }
        fields = fields.child(problem);
    }
    let reason = (!draft.pending).then(|| unavailable(s)).flatten();
    let mut actions = row()
        .w_full()
        .key("launch-actions")
        .h(actions_height)
        .shrink_by(0.)
        .px(content_pad)
        .gap(if narrow { 4.0 } else { 6.0 })
        .items_center()
        .children(
            (!touch && width >= 420. && !draft.pending && reason.is_none()).then(|| {
                let shortcut = if cfg!(target_os = "macos") {
                    "⌘ Return"
                } else {
                    "Ctrl+Enter"
                };
                label(format!(
                    "{shortcut} to {}",
                    if draft.shell || draft.reuse_review {
                        "open"
                    } else {
                        "start"
                    }
                ))
                .font(type_scale::metadata().mono())
            }),
        )
        .child(el().grow(1.0));
    if draft.pending {
        actions = actions.child(
            label(if draft.reuse_review {
                "Opening…"
            } else {
                "Starting…"
            })
            .key("launch-pending")
            .role("status"),
        );
    } else {
        actions = actions
            .child(controls::secondary_button(
                "launch-cancel",
                "Cancel",
                touch,
                State::cancel_launch,
            ))
            .child(with_availability(
                primary_button(
                    "launch-start",
                    if draft.reuse_review {
                        "Open agent"
                    } else if draft.shell {
                        "Open terminal"
                    } else {
                        "Start"
                    },
                    State::submit_launch,
                )
                .min_w(if narrow { 64.0 } else { 80.0 })
                .px(if narrow { 6.0 } else { 10.0 })
                .h(target_size(touch, 30.0)),
                reason.is_none(),
            ));
    }

    let title = controls::dialog_header(heading, short || narrow, touch)
        .h(header_height)
        .pl(content_pad)
        .pr(content_pad)
        .gap(6.)
        .children(reason.map(|message| {
            label(message)
                .key("launch-unavailable")
                .role("status")
                .color(color(theme::WORKING))
                .font(crate::ui::type_scale::metadata())
        }))
        .children(draft.review.as_deref().map(|review| {
            text(review)
                .key("launch-review-reference")
                .font(font(11.0, 550.0).mono())
                .color(color(theme::PROSE))
                .min_w(0.0)
                .truncate_head()
                .help_when_truncated(review)
        }));
    let dialog_label = draft.review.as_deref().map_or_else(
        || heading.to_owned(),
        |review| format!("{heading} for {review}"),
    );
    Some(
        form_overlay("launch-overlay", bounds).px(inset).py(vertical_inset).child(
            crate::ui::controls::dialog("launch-dialog", dialog_label, crate::theme::CHROME)
                .w_full()
                .max_w(610.0)
                .max_h((window_height - 2.0 * vertical_inset).max(0.0))
                .modal_tx(true, dismiss)
                .child(title)
                .child(divider())
                .child(
                    fields
                        .key(FIELDS)
                        .min_h(0.0)
                        .shrink()
                        .max_h(field_space)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .on_layout_tx(move |_: &mut State, _, tx| {
                            if touch {
                                let focus = match tx.focused() {
                                    Some("launch-name") => Some("launch-name"),
                                    Some("launch-cwd") => Some("launch-cwd"),
                                    Some(PROMPT) => Some(PROMPT_REGION),
                                    _ => None,
                                };
                                if let Some(focus) = focus {
                                    tx.scroll_center_unless_visible_in_instant(FIELDS, focus);
                                }
                            }
                            tx.live_only();
                        }),
                )
                .child(divider())
                .child(actions),
        ),
    )
}
