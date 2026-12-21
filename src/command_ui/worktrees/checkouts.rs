use std::path::Path;

use collie::{
    backend::Target,
    review_diff::escaped_path,
    worktree::{Checkout, Repository},
};
use rune::{El, ScrollSpec, col, row, text};

use crate::{
    State,
    command_ui::repositories,
    theme,
    ui::{chrome_button, color, font, label},
};

fn checkout_row(
    target: &Target,
    root: &str,
    checkout: &Checkout,
    opening: bool,
    existing: bool,
) -> El {
    let folder = Path::new(&checkout.path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&checkout.path);
    let folder = escaped_path(folder);
    let branch = match &checkout.branch {
        Some(branch) => escaped_path(branch).into_owned(),
        None => match checkout.revision.as_deref().and_then(|rev| rev.get(..10)) {
            Some(rev) => format!("Detached · {rev}"),
            None => "Detached HEAD".to_owned(),
        },
    };
    let detail = if checkout.bare {
        "Bare repository".to_owned()
    } else if checkout.locked {
        format!("Locked · {branch}")
    } else {
        branch
    };
    let available = checkout.available && !checkout.bare;
    let action = if !available {
        "Unavailable"
    } else if existing {
        "Switch"
    } else {
        "Open"
    };
    let full_path = escaped_path(&checkout.path);
    let mut card = col()
        .key(format!("git-worktree/{}", checkout.path))
        .w_full()
        .gap(3.0)
        .padding(7.0)
        .radius(5.0)
        .fill(color(theme::CHROME))
        .help(full_path.as_ref())
        .child(
            row()
                .w_full()
                .gap(5.0)
                .child(
                    text(folder.as_ref())
                        .grow(1.0)
                        .min_w(0.0)
                        .font(font(12.0, 600.0))
                        .color(color(theme::TEXT))
                        .truncate(),
                )
                .child(text(action).font(font(11.0, 500.0)).color(color(
                    if available && !opening {
                        theme::LINK
                    } else {
                        theme::MUTED
                    },
                ))),
        )
        .child(
            text(&detail)
                .font(font(11.0, 450.0).mono())
                .color(color(theme::MUTED))
                .wrap_anywhere(),
        );
    if Path::new(&checkout.path).parent() != Path::new(root).parent() {
        card = card.child(
            text(full_path.as_ref())
                .font(font(10.0, 450.0).mono())
                .color(color(theme::MUTED))
                .wrap_anywhere(),
        );
    }
    if !available || opening {
        return card;
    }
    let target = target.clone();
    let root = root.to_owned();
    let path = checkout.path.clone();
    card.role("button")
        .label(format!("{action} · {full_path} · {detail}"))
        .focusable(true)
        .focus_ring(1.0, -1.0, color(theme::LINK))
        .press_on_return()
        .hover(color(theme::SELECTED))
        .on_press_tx(crate::journal::press("checkout-open", move |s, tx| {
            repositories::open_checkout(s, &target, &root, &path, tx)
        }))
}

pub(super) fn view(
    s: &State,
    catalog: &crate::command_ui::Catalog<'_>,
    target: &Target,
    repo: &Repository,
    touch: bool,
) -> El {
    let view = &s.command.worktree;
    let expanded = view.listing_root() == Some(&repo.root);
    let root = repo.root.clone();
    let selected = target.clone();
    let toggle = chrome_button(
        "git-worktrees",
        if expanded {
            "Hide worktrees"
        } else {
            "Other worktrees…"
        },
        expanded,
        move |s, _| {
            if s.snapshot.selected.as_ref() == Some(&selected) {
                let view = &mut s.command.worktree;
                if view.listing_root() == Some(&root) {
                    view.checkout_root = None;
                } else {
                    view.checkout_root = Some(root.clone());
                    view.next = None;
                    if let Some(repo) = view
                        .value
                        .as_mut()
                        .and_then(|value| value.repository.as_mut())
                    {
                        repo.checkouts = None;
                        repo.checkout_error = None;
                    }
                }
            }
        },
    )
    .h(super::control_size(touch, 24.0))
    .px(5.0)
    .expanded(expanded);
    let heading = row().key("git-worktree-toggle-row").child(toggle);
    let mut panel = col().w_full().gap(5.0).child(heading);
    if !expanded {
        return panel;
    }
    if let Some(error) = &repo.checkout_error {
        return panel.child(label(error).key("git-worktree-error").wrap());
    }
    let Some(checkouts) = &repo.checkouts else {
        return panel.child(
            label(if view.pending || view.next.is_none() {
                "Reading worktrees…"
            } else {
                "Worktree listing unavailable"
            })
            .key("git-worktree-status")
            .wrap(),
        );
    };
    if checkouts.options.is_empty() {
        return panel.child(label("No other worktrees").key("git-no-worktrees"));
    }
    let opening = repositories::opening_workspace(s);
    if opening {
        panel = panel.child(label("Opening workspace…").key("git-worktree-opening"));
    }
    let targets = repositories::checkout_targets(catalog, target);
    let mut list = col().w_full().gap(4.0);
    for checkout in &checkouts.options {
        list = list.child(checkout_row(
            target,
            &repo.root,
            checkout,
            opening,
            targets.contains_key(checkout.path.trim_end_matches('/')),
        ));
    }
    if checkouts.limited {
        list = list.child(label("Showing the first 120 worktrees").wrap());
    }
    panel.child(
        col()
            .key("git-worktree-list")
            .w_full()
            .max_h(182.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list),
    )
}
