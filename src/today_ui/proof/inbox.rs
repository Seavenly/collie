//! Today's whole-inbox view and Triage decision labels, from a fixture
//! snapshot with fake notes. Needs neither Collie Server nor Rex.
use crate::{
    State,
    proof::{focused, screenshot, step, tap, visible_controls},
};
use anyhow::{Context, Result, ensure};
use collie::today::Snapshot;
use rune::{Key, Runtime};
use serde_json::{Value, json};
use std::path::Path;

/// A fake inbox line and where it stands today.
struct Line {
    title: &'static str,
    tag: &'static str,
    reason: &'static str,
    state: &'static str,
    until: Option<&'static str>,
    source: &'static str,
}

const fn line(
    title: &'static str,
    tag: &'static str,
    reason: &'static str,
    state: &'static str,
    until: Option<&'static str>,
    source: &'static str,
) -> Line {
    Line {
        title,
        tag,
        reason,
        state,
        until,
        source,
    }
}

const INBOX: &[Line] = &[
    line(
        "Renew the staging certificate",
        "mine",
        "Due tomorrow",
        "today",
        None,
        "Ops sync",
    ),
    line(
        "Ask ops about DNS for the docs site",
        "waiting",
        "No update 2w",
        "today",
        None,
        "Platform notes",
    ),
    line(
        "Draft the release notes for version 4.2",
        "mine",
        "New",
        "today",
        None,
        "",
    ),
    line(
        "Review the backup retention policy",
        "mine",
        "Stale 6w",
        "open",
        None,
        "Storage review",
    ),
    line(
        "Follow up on the flaky upload test",
        "mine",
        "",
        "handled",
        None,
        "",
    ),
    line(
        "Book a room for quarterly planning",
        "mine",
        "",
        "snoozed",
        Some("2026-12-28"),
        "",
    ),
    line(
        "Waiting on the vendor quote for monitors",
        "waiting",
        "",
        "open",
        None,
        "Hardware",
    ),
    line(
        "Clean up unused feature flags",
        "mine",
        "Stale 6w",
        "open",
        None,
        "",
    ),
    line(
        "Read the incident review summary",
        "fyi",
        "",
        "open",
        None,
        "Weekly digest",
    ),
    line("Office closes early on Friday", "fyi", "", "open", None, ""),
    line(
        "Update the onboarding checklist",
        "mine",
        "",
        "snoozed",
        Some("2026-12-22"),
        "",
    ),
    line(
        "Confirm the conference talk outline",
        "waiting",
        "Due 2026-12-30",
        "open",
        None,
        "",
    ),
    line(
        "Rotate the shared test account password",
        "mine",
        "New",
        "open",
        None,
        "Security notes",
    ),
    line(
        "New laptop images are available",
        "fyi",
        "",
        "open",
        None,
        "",
    ),
];

fn id(index: usize) -> String {
    format!("i{index:032x}")
}

fn item(index: usize) -> Value {
    let Line {
        title,
        tag,
        reason,
        source,
        ..
    } = &INBOX[index];
    json!({
        "id": id(index),
        "title": title,
        "text": format!("Notes on {}.", title.to_lowercase()),
        "tag": tag,
        "reason": reason,
        "source": source,
        "line": 3 + index,
        "raised": "2026-11-09",
        "due": null,
        "updates": [],
        "refs": [],
    })
}

/// A Today snapshot whose inbox has every standing a row can show. Without
/// `commits` the host has no inbox commits. Without `inbox` it predates the view.
fn snapshot(commits: bool, inbox: bool) -> Result<Snapshot> {
    let picked = INBOX
        .iter()
        .enumerate()
        .filter(|(_, line)| line.state == "today")
        .map(|(index, _)| item(index))
        .collect::<Vec<_>>();
    let skim = INBOX
        .iter()
        .enumerate()
        .filter(|(_, line)| line.tag == "fyi")
        .map(|(index, _)| item(index))
        .collect::<Vec<_>>();
    let entries = INBOX
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let mut entry = item(index);
            entry["state"] = json!(line.state);
            entry["snooze_until"] = json!(line.until);
            entry
        })
        .collect::<Vec<_>>();
    let more = INBOX
        .iter()
        .filter(|line| line.state != "today" && line.tag != "fyi")
        .count();
    let mut triage = json!({
        "items": picked,
        "brief": [{
            "id": format!("b{:032x}", 1),
            "title": "Reply to the design review comments",
            "text": "Two open questions on the cache layout.",
            "tag": "mine",
            "reason": "",
            "source": "standup",
            "line": null,
            "raised": null,
            "due": null,
        }],
        "skim": skim,
        "fyi": skim.len(),
        "more": more,
        "handled": 1,
        "had_items": true,
        "issue": null,
        "undo": null,
        "history": [{
            "item": id(4),
            "title": INBOX[4].title,
            "snooze_until": null,
            "undo_token": null,
            "commit": null,
        }],
    });
    if inbox {
        triage["inbox"] = json!(entries);
    }
    serde_json::from_value(json!({
        "configured": true,
        "scope": "a".repeat(64),
        "notes_cwd": null,
        "inbox_context": false,
        "notes_editor": false,
        "inbox_revision": commits.then_some("fixture-revision"),
        "inbox_write_issue": null,
        "inbox_receipt": null,
        "today": "2026-12-21",
        "day": "2026-12-21",
        "day_label": "Monday",
        "weekday": "Monday",
        "clock": null,
        "days": ["2026-12-21"],
        "brief": null,
        "brief_run": null,
        "triage": triage,
        "issue": null,
        "restored_item": null,
    }))
    .context("Inbox fixture snapshot")
}

fn show(rt: &mut Runtime<State>, snapshot: Snapshot) {
    rt.update(|s, tx| {
        if !s.today.open {
            s.show_today(tx);
        }
        s.today.inbox = Default::default();
        s.today.selected = None;
        s.today.snapshot = Some(snapshot);
        s.today.error = None;
    });
    for _ in 0..4 {
        step(rt);
    }
}

/// The text an element draws, or the first text inside it, as a button's caption.
fn text_of(rt: &Runtime<State>, key: &str) -> Option<String> {
    let nodes = rt.elements();
    let index = nodes
        .iter()
        .position(|node| node.key.as_deref() == Some(key))?;
    nodes[index].text.clone().or_else(|| {
        nodes
            .iter()
            .find(|node| node.parent == Some(index) && node.text.is_some())
            .and_then(|node| node.text.clone())
    })
}

fn help_of(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(key))
        .and_then(|node| node.help)
}

fn shown_rows(rt: &Runtime<State>) -> usize {
    rt.state.today.visible_items().len()
}

fn press_key(rt: &mut Runtime<State>, key: Key) {
    rt.key(key.into());
    step(rt);
    step(rt);
}

fn letter(rt: &mut Runtime<State>, letter: &str) {
    press_key(rt, Key::Text(letter.into()));
}

pub(crate) fn run(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    desktop(rt, dir)?;
    without_commits(rt, dir)?;
    older_host(rt)?;
    laptop(rt, dir)?;
    phone(rt, dir)?;
    println!("PASS Today opens the whole inbox, filters it, and labels Done, Dismiss and Drop");
    Ok(())
}

fn desktop(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_viewport((1360.0, 840.0), 1.0);
    show(rt, snapshot(true, true)?);
    let more = rt.state.today.triage().context("Fixture triage")?.more;
    ensure!(
        text_of(rt, "today-inbox-open")
            .is_some_and(|caption| caption == format!("{more} more in inbox")),
        "Today's list should open the inbox from its count of remaining items"
    );
    // Today's list: an inbox item can be completed or dropped, with commits.
    let first = format!("triage/{}", id(0));
    tap(rt, &first)?;
    visible_controls(
        rt,
        &[
            &format!("{first}/done"),
            &format!("{first}/drop"),
            &format!("{first}/week"),
        ],
    )?;
    ensure!(text_of(rt, &format!("{first}/done")).as_deref() == Some("Done & commit"));
    ensure!(text_of(rt, &format!("{first}/drop")).as_deref() == Some("Drop"));
    let brief = format!("triage/b{:032x}", 1);
    tap(rt, &brief)?;
    ensure!(text_of(rt, &format!("{brief}/done")).as_deref() == Some("Done today"));
    ensure!(
        rt.find(&format!("{brief}/drop")).is_none(),
        "Brief items cannot be dropped"
    );
    tap(rt, &first)?;
    screenshot(rt, &dir.join("today-inbox-entry.png"))?;

    tap(rt, "today-inbox-open")?;
    ensure!(rt.state.today.browsing_inbox(), "The inbox did not open");
    ensure!(
        shown_rows(rt) == INBOX.len(),
        "The inbox should list every open item"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("Inbox")),
        "The inbox should name itself in the Triage heading"
    );
    ensure!(
        text_of(rt, "today-triage-count").as_deref() == Some(&*format!("{} open", INBOX.len()))
    );
    ensure!(
        rt.state.today.selected.as_deref() == Some(id(0).as_str()),
        "Opening the inbox keeps the selected item"
    );
    for (index, caption) in [
        (0, "Today"),
        (4, "Dismissed today"),
        (5, "Snoozed until Dec 28"),
    ] {
        ensure!(
            text_of(rt, &format!("triage/{}/state", id(index))).as_deref() == Some(caption),
            "Row {index} should show {caption}"
        );
    }
    ensure!(
        rt.find(&format!("triage/{}/state", id(3))).is_none(),
        "An open row has no standing"
    );
    let mine = INBOX.iter().filter(|line| line.tag == "mine").count();
    ensure!(
        text_of(rt, "today-inbox-tag/mine").as_deref() == Some("Mine")
            && text_of(rt, "today-inbox-tag/mine/count") == Some(mine.to_string())
    );
    visible_controls(
        rt,
        &[
            "today-inbox-query",
            "today-inbox-tag/all",
            "today-inbox-tag/fyi",
            "today-inbox-back",
        ],
    )?;
    ensure!(
        rt.find("today-skim").is_none(),
        "The inbox's FYI filter replaces Skim"
    );
    screenshot(rt, &dir.join("today-inbox.png"))?;

    // Select an item outside today's list. It has the same actions.
    let stale = format!("triage/{}", id(3));
    tap(rt, &stale)?;
    for action in ["done", "tomorrow", "week", "drop"] {
        visible_controls(rt, &[&format!("{stale}/{action}")])?;
    }
    ensure!(
        help_of(rt, &format!("{stale}/drop")).is_some_and(|help| help.contains("dropped")),
        "Drop should explain that it commits the line as dropped"
    );
    screenshot(rt, &dir.join("today-inbox-selected.png"))?;

    // Keyboard: rows, then search above the first one.
    rt.update(|_, tx| tx.focus(format!("triage/{}", id(1)), true));
    step(rt);
    letter(rt, "k");
    letter(rt, "k");
    ensure!(
        focused(rt, "today-inbox-query"),
        "Up from the first inbox row should reach search"
    );
    rt.paste("dns");
    step(rt);
    step(rt);
    ensure!(
        shown_rows(rt) == 1,
        "Search should match the title, found {}",
        shown_rows(rt)
    );
    letter(rt, "x");
    ensure!(
        rt.state.today.pending_decision.is_none()
            && rt.state.today.decision_error.is_none()
            && shown_rows(rt) == 0,
        "Typing X in search should edit the query, not drop an item"
    );
    visible_controls(rt, &["today-inbox-empty"])?;
    tap(rt, "today-inbox-clear")?;
    ensure!(focused(rt, "today-inbox-query") && shown_rows(rt) == INBOX.len());
    rt.paste("platform");
    step(rt);
    ensure!(shown_rows(rt) == 1, "Search should match the source");
    visible_controls(rt, &["today-inbox-clear"])?;
    screenshot(rt, &dir.join("today-inbox-search.png"))?;
    press_key(rt, Key::Down);
    ensure!(
        focused(rt, &format!("triage/{}", id(1))),
        "Down from search should reach the first match"
    );
    rt.update(|_, tx| tx.focus("today-inbox-query", true));
    step(rt);
    press_key(rt, Key::Escape);
    ensure!(
        shown_rows(rt) == INBOX.len(),
        "Escape should clear the search first"
    );
    ensure!(rt.state.today.browsing_inbox());

    tap(rt, "today-inbox-tag/waiting")?;
    let waiting = INBOX.iter().filter(|line| line.tag == "waiting").count();
    ensure!(
        shown_rows(rt) == waiting,
        "The Waiting filter should leave {waiting} rows"
    );
    ensure!(
        text_of(rt, "today-triage-count").as_deref()
            == Some(&*format!("{waiting} of {}", INBOX.len()))
    );
    screenshot(rt, &dir.join("today-inbox-waiting.png"))?;
    tap(rt, "today-inbox-tag/all")?;

    // Escape returns from the inbox to today's list, and I opens it again.
    rt.update(|s, tx| {
        s.today.selected = Some(id(7));
        tx.focus(format!("triage/{}", id(7)), true);
    });
    step(rt);
    press_key(rt, Key::Escape);
    ensure!(
        !rt.state.today.browsing_inbox(),
        "Escape should leave the inbox"
    );
    ensure!(
        focused(rt, "today-inbox-open"),
        "Leaving the inbox restores its launcher"
    );
    ensure!(
        rt.state.today.selected.is_none(),
        "An item outside today's list is not kept selected"
    );
    letter(rt, "i");
    ensure!(rt.state.today.browsing_inbox(), "I should open the inbox");
    letter(rt, "i");
    ensure!(
        !rt.state.today.browsing_inbox(),
        "I should return to today's list"
    );
    Ok(())
}

fn without_commits(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    show(rt, snapshot(false, true)?);
    let first = format!("triage/{}", id(0));
    tap(rt, &first)?;
    ensure!(text_of(rt, &format!("{first}/done")).as_deref() == Some("Dismiss for today"));
    ensure!(
        help_of(rt, &format!("{first}/done")).is_some_and(
            |help| help.contains("until midnight") && help.contains("\"inbox_git\": true")
        ),
        "Dismiss should explain that it only hides the item and how to enable commits"
    );
    ensure!(
        rt.find(&format!("{first}/drop")).is_none(),
        "Drop needs inbox commits"
    );
    screenshot(rt, &dir.join("today-dismiss-for-today.png"))?;
    rt.update(|_, tx| tx.focus(first.clone(), true));
    step(rt);
    letter(rt, "x");
    ensure!(
        rt.state.today.pending_decision.is_none() && rt.state.today.decision_error.is_none(),
        "X does nothing without inbox commits"
    );
    tap(rt, "today-inbox-open")?;
    let dismissed = format!("triage/{}", id(4));
    tap(rt, &dismissed)?;
    ensure!(
        rt.find(&format!("{dismissed}/done")).is_none()
            && rt.find(&format!("{dismissed}/tomorrow")).is_some(),
        "An item dismissed today offers snoozes, not another dismissal"
    );
    Ok(())
}

fn older_host(rt: &mut Runtime<State>) -> Result<()> {
    show(rt, snapshot(true, false)?);
    ensure!(
        rt.find("today-inbox-open").is_none(),
        "Hosts without the inbox view hide its entry point"
    );
    let more = rt.state.today.triage().context("Fixture triage")?.more;
    ensure!(
        text_of(rt, "today-triage-summary")
            .is_some_and(|caption| caption == format!("{more} more in inbox"))
    );
    rt.update(|_, tx| tx.focus("today-triage", true));
    step(rt);
    letter(rt, "i");
    ensure!(!rt.state.today.browsing_inbox());
    Ok(())
}

fn laptop(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    show(rt, snapshot(true, true)?);
    crate::proof::laptop_scale(rt, true);
    tap(rt, "today-inbox-open")?;
    tap(rt, &format!("triage/{}", id(5)))?;
    rt.update(|_, tx| {
        tx.scroll_into_view_in("today-triage-scroll", format!("triage/{}/actions", id(5)));
    });
    for _ in 0..3 {
        step(rt);
    }
    visible_controls(rt, &["today-inbox-back", &format!("triage/{}/done", id(5))])?;
    screenshot(rt, &dir.join("today-inbox-125.png"))?;
    crate::proof::laptop_scale(rt, false);
    Ok(())
}

fn phone(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_touch_controls(true);
    for width in [390.0, 320.0] {
        rt.set_viewport((width, 800.0), 1.0);
        show(rt, snapshot(true, true)?);
        rt.update(|s, _| {
            s.compact_today_terminal = false;
            s.today.reading_pane = super::super::ReadingPane::Triage;
        });
        step(rt);
        ensure!(
            rt.state.compact_layout,
            "The phone fixture should use the compact layout"
        );
        let name = width as u32;
        visible_controls(rt, &["today-inbox-open"])?;
        screenshot(rt, &dir.join(format!("today-inbox-phone-entry-{name}.png")))?;
        tap(rt, "today-inbox-open")?;
        ensure!(
            rt.state.today.browsing_inbox(),
            "The inbox did not open at {width}"
        );
        visible_controls(
            rt,
            &[
                "today-inbox-query",
                "today-inbox-back",
                "today-inbox-tag/all",
                "today-inbox-tag/fyi",
            ],
        )?;
        for key in ["today-inbox-back", "today-inbox-tag/mine"] {
            let [_, _, w, h] = rt.presented(key).context(key)?.0;
            ensure!(
                w >= 44.0 - 0.5 && h >= 44.0 - 0.5,
                "{key} is {w}x{h} at {width}"
            );
        }
        screenshot(rt, &dir.join(format!("today-inbox-phone-{name}.png")))?;
        let snoozed = format!("triage/{}", id(5));
        tap(rt, &snoozed)?;
        visible_controls(
            rt,
            &[&format!("{snoozed}/state"), &format!("{snoozed}/done")],
        )?;
        screenshot(
            rt,
            &dir.join(format!("today-inbox-phone-selected-{name}.png")),
        )?;
        crate::proof::android_back(rt);
        ensure!(
            !rt.state.today.browsing_inbox(),
            "Android Back should leave the inbox at {width}"
        );
    }
    rt.set_touch_controls(false);
    Ok(())
}
