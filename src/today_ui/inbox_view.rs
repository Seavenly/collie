//! The whole open inbox inside Triage, with search, tag filters and each
//! item's standing today. Its rows reuse the Triage row and actions.
use collie::today::{InboxEntry, InboxState};
use rune::{El, Key, KeyEvent, Tx, col, row};

use super::Today;
use crate::{
    State, theme,
    ui::{chrome_button, color, controls::target_size, label},
};

pub(super) const QUERY: &str = "today-inbox-query";
/// Opens the inbox from today's triage list.
pub(super) const OPEN: &str = "today-inbox-open";
/// Returns from the inbox to today's triage list, in the same header slot.
pub(super) const BACK: &str = "today-inbox-back";
const CLEAR: &str = "today-inbox-clear";
const TAG: &str = "today-inbox-tag/";
const SCROLL: &str = "today-triage-scroll";

#[derive(Default)]
pub(super) struct Browser {
    pub(super) open: bool,
    query: rune::TextEdit,
    tag: Tag,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tag {
    #[default]
    All,
    Mine,
    Waiting,
    Fyi,
}

impl Tag {
    const ALL: [Self; 4] = [Self::All, Self::Mine, Self::Waiting, Self::Fyi];

    fn caption(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Mine => "Mine",
            Self::Waiting => "Waiting",
            Self::Fyi => "FYI",
        }
    }

    fn key(self) -> String {
        format!("{TAG}{}", self.caption().to_lowercase())
    }

    fn includes(self, tag: &str) -> bool {
        match self {
            Self::All => true,
            Self::Mine => tag == "mine",
            Self::Waiting => tag == "waiting",
            Self::Fyi => tag == "fyi",
        }
    }
}

pub(super) fn owns_focus(key: &str) -> bool {
    matches!(key, QUERY | OPEN | BACK | CLEAR) || key.starts_with(TAG)
}

/// One pass supplies the header, badges, list and empty state. Counts reflect
/// the text search across every tag, even when a single tag is selected.
pub(super) struct InboxResults<'a> {
    pub(super) rows: Vec<&'a InboxEntry>,
    total: usize,
    counts: [usize; Tag::ALL.len()],
}

impl<'a> InboxResults<'a> {
    fn new(entries: impl Iterator<Item = &'a InboxEntry>, query: &str, selected: Tag) -> Self {
        let query = query.trim().to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut results = Self {
            rows: Vec::new(),
            total: 0,
            counts: [0; Tag::ALL.len()],
        };
        for entry in entries {
            results.total += 1;
            let item = &entry.item;
            if !terms.is_empty() {
                let fields = [&item.title, &item.text, &item.source].map(|field| field.to_lowercase());
                if !terms.iter().all(|&term| fields.iter().any(|field| field.contains(term))) {
                    continue;
                }
            }
            for tag in Tag::ALL {
                if tag.includes(&item.tag) {
                    results.counts[tag as usize] += 1;
                }
            }
            if selected.includes(&item.tag) {
                results.rows.push(entry);
            }
        }
        results
    }

    pub(super) fn tally(&self) -> String {
        let shown = self.rows.len();
        if shown == self.total {
            format!("{} open", self.total)
        } else {
            format!("{shown} of {}", self.total)
        }
    }

    pub(super) fn empty(&self) -> Option<El> {
        if !self.rows.is_empty() {
            return None;
        }
        let message = if self.total == 0 {
            "The inbox has no open items."
        } else {
            "No open inbox items match."
        };
        Some(
            crate::ui::controls::Feedback::Empty
                .row(message)
                .key("today-inbox-empty"),
        )
    }
}

/// Where an item stands today: the row's caption, its full wording for
/// help and assistive technology, and its tone. A compact row uses short words.
pub(super) struct Standing {
    pub(super) caption: String,
    pub(super) full: String,
    pub(super) tone: theme::Role,
}

pub(super) fn standing(entry: &InboxEntry, compact: bool) -> Option<Standing> {
    let (caption, full, tone) = match entry.state {
        InboxState::Today => ("Today".into(), "In today's list".into(), theme::IRIS),
        InboxState::Handled => (
            if compact {
                "Dismissed"
            } else {
                "Dismissed today"
            }
            .into(),
            "Dismissed today".into(),
            theme::MUTED,
        ),
        InboxState::Snoozed => match &entry.snooze_until {
            Some(day) => (
                format!(
                    "{} {}",
                    if compact { "Until" } else { "Snoozed until" },
                    short_date(day)
                ),
                format!("Snoozed until {day}"),
                theme::MUTED,
            ),
            None => ("Snoozed".into(), "Snoozed".into(), theme::MUTED),
        },
        InboxState::Open => return None,
    };
    Some(Standing {
        caption,
        full,
        tone,
    })
}

/// "2026-12-28" reads as "Dec 28". Other text is shown as it is.
fn short_date(day: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = day.splitn(3, '-');
    let (Some(_), Some(month), Some(date)) = (parts.next(), parts.next(), parts.next()) else {
        return day.to_owned();
    };
    match (month.parse::<usize>(), date.parse::<u8>()) {
        (Ok(month @ 1..=12), Ok(date)) => format!("{} {date}", MONTHS[month - 1]),
        _ => day.to_owned(),
    }
}

impl Today {
    fn inbox_entries(&self) -> Option<&[InboxEntry]> {
        self.triage()?.inbox.as_deref()
    }

    pub(super) fn browsing_inbox(&self) -> bool {
        self.inbox.open && self.inbox_entries().is_some()
    }

    pub(super) fn inbox_results(&self) -> Option<InboxResults<'_>> {
        if !self.inbox.open {
            return None;
        }
        Some(InboxResults::new(
            self.inbox_entries()?.iter(),
            &self.inbox.query.text,
            self.inbox.tag,
        ))
    }

    /// A host without the full inbox, or a different notes scope, starts
    /// again from today's list.
    pub(super) fn sync_inbox(&mut self, scope_changed: bool) {
        if scope_changed {
            self.inbox = Browser::default();
        } else if self.inbox_entries().is_none() {
            self.inbox.open = false;
        }
    }

    pub(super) fn open_inbox(&mut self, tx: &mut Tx) {
        if self.inbox_entries().is_none() || self.inbox.open {
            return;
        }
        self.inbox.open = true;
        self.more_open = None;
        self.updates_open = None;
        let keyboard = tx.by_keys();
        if self.selected.as_ref().is_some_and(|id| self.shows(id)) {
            if keyboard {
                self.focus_selected(tx);
            } else {
                self.reveal_selected(tx);
                tx.focus_when_shown(BACK, false);
            }
            return;
        }
        self.selected = None;
        tx.scroll_to_instant(SCROLL, 0.0, 0.0);
        let first = self.visible_items().first().map(|item| item.id.clone());
        match first.filter(|_| keyboard) {
            Some(id) => {
                self.selected = Some(id);
                self.focus_selected(tx);
            }
            None => tx.focus_when_shown(BACK, keyboard),
        }
    }

    /// Return to today's list. Focus follows the selected item when it is
    /// one of today's, and otherwise returns to the control that opened the inbox.
    pub(super) fn close_inbox(&mut self, tx: &mut Tx) {
        if !self.inbox.open {
            return;
        }
        self.inbox.open = false;
        self.more_open = None;
        self.updates_open = None;
        if self.selected.as_ref().is_some_and(|id| self.shows(id)) {
            if tx.by_keys() {
                self.focus_selected(tx);
            } else {
                self.reveal_selected(tx);
                tx.focus_when_shown(OPEN, false);
            }
        } else {
            self.selected = None;
            tx.scroll_to_instant(SCROLL, 0.0, 0.0);
            tx.focus_when_shown(OPEN, tx.by_keys());
        }
    }

    pub(super) fn toggle_inbox(&mut self, tx: &mut Tx) {
        if self.inbox.open {
            self.close_inbox(tx);
        } else {
            self.open_inbox(tx);
        }
    }

    fn shows(&self, id: &str) -> bool {
        self.visible_items().iter().any(|item| item.id == id)
    }

    /// A narrower search keeps the selection only while its row remains.
    fn filter_changed(&mut self, tx: &mut Tx) {
        if self.selected.as_ref().is_some_and(|id| !self.shows(id)) {
            self.selected = None;
            self.updates_open = None;
            self.more_open = None;
        }
        tx.scroll_to_instant(SCROLL, 0.0, 0.0);
    }

    fn focus_first_row(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self.visible_items().first().map(|item| item.id.clone()) else {
            return false;
        };
        self.selected = Some(id);
        self.focus_selected(tx);
        true
    }

    pub(super) fn focus_inbox_search(&self, tx: &mut Tx) {
        tx.focus_when_shown(QUERY, true);
        tx.scroll_to_instant(SCROLL, 0.0, 0.0);
    }
}

fn query_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    match event.key {
        Key::Escape => {
            if tx.key_repeat() {
                return true;
            }
            if s.today.inbox.query.text.is_empty() {
                s.today.close_inbox(tx);
            } else {
                s.today.inbox.query = rune::TextEdit::default();
                s.today.filter_changed(tx);
            }
            true
        }
        Key::Down | Key::Enter => {
            if !tx.key_repeat() {
                s.today.focus_first_row(tx);
            }
            true
        }
        _ => false,
    }
}

/// The trailing header control that switches between today's list and the inbox.
/// `roomy` leaves space to name how many items are outside today's list.
pub(super) fn switch(
    s: &State,
    triage: &collie::today::Triage,
    count: usize,
    roomy: bool,
    touch: bool,
) -> Option<El> {
    let entries = triage.inbox.as_ref()?;
    let height = target_size(touch, 24.0);
    if s.today.inbox.open {
        return Some(
            chrome_button(BACK, "‹ Today", false, |s, tx| s.today.close_inbox(tx))
                .gap(4.)
                .children((count > 0).then(|| crate::ui::controls::count_badge("today-inbox-back/count", count)))
                .label(format!("Back to today's triage, {count} items"))
                .help("Back to today's triage (I or Escape)")
                .shortcut_hint("Escape")
                .h(height)
                .min_w(if touch { 44.0 } else { 0.0 })
                .px(6.0),
        );
    }
    let caption = if count > 0 && triage.more > 0 && roomy {
        format!("{} more in inbox", triage.more)
    } else {
        "Inbox".to_owned()
    };
    Some(
        chrome_button(OPEN, &caption, false, |s, tx| s.today.open_inbox(tx))
            .key(OPEN)
            .label(format!("Open the inbox, {} open items", entries.len()))
            .help("Show every open inbox item (I)")
            .h(height)
            .min_w(if touch { 44.0 } else { 0.0 })
            .shrink()
            .px(6.0)
            .gap(4.0)
            .child(label("›").a11y_hidden()),
    )
}

/// Search and tag filters. On a wide pane they share one row.
pub(super) fn filters(s: &State, results: &InboxResults<'_>, width: f32, touch: bool) -> El {
    let browser = &s.today.inbox;
    let height = target_size(touch, 26.0);
    let query = crate::ui::controls::search_input(
        &browser.query,
        QUERY,
        "Search the inbox",
        SCROLL,
        if width < 300.0 {
            "Search…"
        } else {
            "Search titles, notes and sources…"
        },
    )
    .align_y(rune::Align::Center)
    .px(8.0)
    .radius(5.0)
    .fill(color(theme::FIELD))
    .border(1.0, color(theme::BORDER))
    .focus_ring(1.0, -1.0, color(theme::LINK))
    .on_edit(|s: &mut State| &mut s.today.inbox.query)
    .on_input_change(|s: &mut State, tx| s.today.filter_changed(tx))
    .on_input_key(query_key);
    let clear = (!browser.query.text.is_empty()).then(|| {
        crate::ui::controls::clear_search(CLEAR, QUERY, touch, |s, tx| {
            s.today.inbox.query = rune::TextEdit::default();
            s.today.filter_changed(tx);
        })
    });
    let field = crate::ui::controls::search_field(query, clear, height, touch)
        .grow(1.0)
        .min_w(0.0);
    let narrow = width < 300.0;
    let tags = crate::ui::controls::segmented_group("Filter the inbox by tag")
        .key("today-inbox-tags")
        .flex_wrap()
        .children(Tag::ALL.into_iter().map(|tag| {
            let count = results.counts[tag as usize];
            let selected = browser.tag == tag;
            crate::ui::controls::segment("today-inbox-tags", &tag.key(), tag.caption(), selected, touch, move |s, tx| {
                s.today.inbox.tag = tag;
                s.today.filter_changed(tx);
            })
            .children((!narrow).then(|| crate::ui::controls::count_badge(format!("{}/count", tag.key()), count)))
            .label(format!("{}, {count} items", tag.caption()))
            .help(match tag {
                Tag::All => "Show every open inbox item".to_owned(),
                _ => format!("Show only #{} items", tag.caption().to_lowercase()),
            })
            .h(target_size(touch, 24.0))
            .min_w(if touch { 44.0 } else { 0.0 })
            .px(if narrow { 4.0 } else { 7.0 })
        }));
    let content = if width >= 520.0 {
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(field)
            .child(tags)
    } else {
        col()
            .w_full()
            .gap(4.0)
            .child(row().w_full().child(field))
            .child(tags)
    };
    content.key("today-inbox-filters").pb(2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use collie::today::Item;

    fn item(title: &str, text: &str, source: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": "i1", "title": title, "text": text, "tag": "mine", "reason": "",
            "source": source, "line": 1, "raised": null, "due": null,
        }))
        .expect("item")
    }

    fn entry(tag: &str, text: &str) -> InboxEntry {
        let mut item = item("Renew the staging certificate", text, "Ops sync");
        item.tag = tag.into();
        InboxEntry { item, state: InboxState::Open, snooze_until: None }
    }

    #[test]
    fn search_matches_every_term_across_title_notes_and_source() {
        let entries = [entry("mine", "Expires Friday")];
        for (query, shown) in [("", 1), ("  STAGING  friday ", 1), ("ops", 1), ("staging dns", 0)] {
            assert_eq!(InboxResults::new(entries.iter(), query, Tag::All).rows.len(), shown);
        }
    }

    #[test]
    fn inbox_counts_and_rows_share_one_scan() {
        let entries = [
            entry("mine", "Friday"),
            entry("waiting", "Friday"),
            entry("fyi", "Monday"),
            entry("other", "Friday"),
        ];
        for (query, counts) in [
            ("   ", [4096, 1024, 1024, 1024]),
            ("ops FRIDAY", [3072, 1024, 1024, 0]),
        ] {
            let mut visits = 0;
            let input = entries.iter().cycle().take(4096).inspect(|_| visits += 1);
            let results = InboxResults::new(input, query, Tag::Mine);
            assert_eq!(results.tally(), "1024 of 4096");
            assert_eq!(results.counts, counts);
            assert!(results.rows.iter().all(|entry| entry.item.tag == "mine"));
            assert!(results.empty().is_none());
            assert_eq!(visits, 4096);
        }
    }

    #[test]
    fn snoozed_rows_name_the_day() {
        assert_eq!(short_date("2026-12-28"), "Dec 28");
        assert_eq!(short_date("2027-01-04"), "Jan 4");
        assert_eq!(short_date("next week"), "next week");
        assert_eq!(short_date("2026-13-01"), "2026-13-01");
    }
}
