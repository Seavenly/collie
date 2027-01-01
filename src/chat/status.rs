//! What the conversation is running on: its model, effort and context use.
//! Everything shown comes from the provider's own records.
use super::*;
use crate::{
    theme,
    ui::{color, controls, type_scale},
};
use collie_protocol::chat::{ContextWindow, effort_label};
use rune::{El, row, text};
use std::sync::mpsc::TryRecvError;

type Pending = std::sync::mpsc::Receiver<Result<ContextWindow, String>>;

/// Claude's transcript leaves out the context limit, so ask the server once
/// for each model the conversation runs.
#[derive(Default)]
pub(super) struct Limit {
    model: String,
    pending: Option<Pending>,
    window: Option<u64>,
    retry: Option<Instant>,
}

/// A choice from the picker, shown until a reply reports what it ran on.
pub(super) struct Chosen {
    pub(super) model: String,
    pub(super) effort: Option<String>,
    pub(super) before: collie_protocol::chat::Usage,
}

const RETRY: Duration = Duration::from_secs(60);

impl Limit {
    pub(super) fn of(&self, model: Option<&str>) -> Option<u64> {
        self.window.filter(|_| model == Some(self.model.as_str()))
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(c) = &mut s.chat else { return false };
    if let Some(pending) = &c.limit.pending {
        let result = match pending.try_recv() {
            Err(TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(80));
                return false;
            }
            Err(TryRecvError::Disconnected) => None,
            Ok(result) => result.ok(),
        };
        c.limit.pending = None;
        c.limit.window = result.map(|r| r.window);
        c.limit.retry = c.limit.window.is_none().then(|| Instant::now() + RETRY);
        return c.limit.window.is_some();
    }
    if c.archive || c.launching || c.usage.tokens.is_none() || c.usage.window.is_some() {
        return false;
    }
    let Some(model) = c.usage.model.as_ref().filter(|m| m.starts_with("claude-")) else {
        return false;
    };
    let due = c.limit.model != *model || c.limit.retry.is_some_and(|at| Instant::now() >= at);
    if !due {
        return false;
    }
    let pending = s.server_worker.as_ref().and_then(|w| w.context_window(&c.owner, model).ok());
    c.limit = Limit {
        model: model.clone(),
        retry: pending.is_none().then(|| Instant::now() + RETRY),
        pending,
        window: None,
    };
    tx.wake_after(Duration::from_millis(80));
    false
}

/// `claude-opus-5-6` as "Opus 5.6" and `gpt-6.3-astra` as "GPT-6.3 Astra".
/// An id with another shape stays as the provider wrote it.
pub(super) fn model_name(id: &str) -> String {
    let title = |word: &str| {
        let mut chars = word.chars();
        chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
    };
    let number = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if let Some(rest) = id.strip_prefix("claude-") {
        let words: Vec<_> = rest
            .split('-')
            // A release date only distinguishes snapshots of the same model.
            .filter(|w| !(w.len() == 8 && number(w)))
            .collect();
        let (version, family): (Vec<&str>, Vec<&str>) = words.into_iter().partition(|w| number(w));
        if !version.is_empty() && !family.is_empty() {
            let family = family.into_iter().map(title).collect::<Vec<_>>().join(" ");
            return format!("{family} {}", version.join("."));
        }
    } else if let Some(rest) = id.strip_prefix("gpt-") {
        let mut words = rest.split('-');
        let version = words.next().unwrap_or_default();
        let name = std::iter::once(format!("GPT-{version}")).chain(words.map(title));
        return name.collect::<Vec<_>>().join(" ");
    }
    id.to_owned()
}

fn running(c: &Chat) -> Option<(String, Option<String>)> {
    // Chat reads the same history again after the restart, so only usage that
    // differs from before the choice comes from a new reply.
    if let Some(chosen) = &c.chosen
        && (c.usage == Default::default() || c.usage == chosen.before)
    {
        return Some((chosen.model.clone(), chosen.effort.as_deref().map(effort_label)));
    }
    let model = c.usage.model.as_deref()?;
    Some((model_name(model), c.usage.effort.as_deref().map(effort_label)))
}

/// 126,431 as "126k" and 1,000,000 as "1M".
pub(super) fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..999_500 => format!("{}k", (n + 500) / 1_000),
        _ => {
            let tenths = (n + 50_000) / 100_000;
            if tenths.is_multiple_of(10) {
                format!("{}M", tenths / 10)
            } else {
                format!("{}.{}M", tenths / 10, tenths % 10)
            }
        }
    }
}

pub(super) fn percent(used: u64, limit: u64) -> String {
    match used as f64 * 100. / limit as f64 {
        p if p > 0. && p < 1. => "<1%".into(),
        // Never round up to a full context.
        p => format!("{:.0}%", if p < 100. { p.min(99.) } else { p }),
    }
}

fn tone(used: u64, limit: u64) -> rune::Color {
    color(if used as f64 >= limit as f64 * 0.9 { theme::WORKING } else { theme::MUTED })
}

/// Model and effort as a quiet button that opens the picker, then context
/// use, above the desktop composer.
pub(crate) fn desktop(s: &State) -> Option<El> {
    let c = s.chat.as_ref()?;
    let mut bar = row().key("chat-status").items_center().gap(10.).min_w(0.);
    let mut shown = false;
    if let Some((model, effort)) = running(c) {
        shown = true;
        let spoken = effort.as_ref().map_or_else(
            || format!("Model {model}"),
            |e| format!("Model {model}, {e} effort"),
        );
        let label = row().items_center().gap(5.).shrink().min_w(0.)
            .child(text(&model).truncate().font(type_scale::metadata()).color(color(theme::TEXT)))
            .children(effort.map(|e| text(e).font(type_scale::metadata()).color(color(theme::MUTED))));
        bar = bar.child(
            controls::toolbar_button("chat-status-model", "", false, model::open)
                .label(format!("{spoken}. Change model and effort"))
                .help("Change model and effort")
                .press_on_return()
                .h(22.).px(6.).shrink().min_w(0.)
                .child(label),
        );
    }
    if let Some((used, limit)) = c.context() {
        shown = true;
        let left = format!(
            "Context: {} of {} tokens used, {} left",
            count(used), count(limit), count(limit - used),
        );
        let ink = tone(used, limit);
        let share = percent(used, limit);
        let caption = format!("{share} of {}", count(limit));
        bar = bar.child(
            // In a narrow pane the meter gives way before the model's name.
            row().key("chat-status-context").items_center().gap(6.).shrink_by(8.).min_w(0.)
                .label(&left).help(&left)
                .child(controls::progress_track(used as f32 / limit as f32,
                    if ink == color(theme::MUTED) { color(theme::LINK) } else { ink })
                    .w(48.).shrink().min_w(0.).fill(color(theme::MUTED).alpha(0.35)))
                .child(text(caption).font(type_scale::metadata()).color(ink).shrink_by(0.)),
        );
    } else if let Some(used) = c.usage.tokens {
        shown = true;
        bar = bar.child(text(format!("{} tokens", count(used))).font(type_scale::metadata())
            .color(color(theme::MUTED)).shrink_by(0.).key("chat-status-context"));
    }
    // End in line with the send button.
    shown.then(|| bar.w_full().h(24.).pl(10.).pr(11.).pt(4.).justify_end())
}

/// The phone's draft handle stays in the center, with the model, effort and
/// context use to its right. The whole row still drags and expands the draft.
pub(crate) fn handle(s: &State, grip: El) -> El {
    let Some(c) = &s.chat else { return grip };
    let quiet = |value: String| text(value).font(type_scale::metadata())
        .color(color(theme::MUTED)).a11y_hidden();
    let (model, effort) = running(c).unzip();
    let context = match c.context() {
        Some((used, limit)) => Some((percent(used, limit), tone(used, limit))),
        None => c.usage.tokens.map(|n| (count(n), color(theme::MUTED))),
    };
    // A long model name gives way before its effort or the context use.
    row().w_full().items_center().gap(8.)
        .child(row().w(0.).grow(1.))
        .child(grip.shrink_by(0.))
        .child(row().w(0.).grow(1.).min_w(0.).justify_end().items_center().gap(5.)
            .children(model.map(|m| quiet(m).truncate().shrink().min_w(0.)))
            .children(effort.flatten().map(|e| quiet(e).shrink_by(0.)))
            .children(context.map(|(value, ink)| quiet(value).color(ink).shrink_by(0.))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_ids_read_as_product_names() {
        for (id, name) in [
            ("claude-opus-5-6", "Opus 5.6"),
            ("claude-haiku-4-5-20251001", "Haiku 4.5"),
            ("claude-3-5-sonnet-20241022", "Sonnet 3.5"),
            ("gpt-6.3-astra", "GPT-6.3 Astra"),
            ("gpt-5", "GPT-5"),
            ("claude-next", "claude-next"),
            ("local/model", "local/model"),
        ] {
            assert_eq!(model_name(id), name);
        }
    }

    #[test]
    fn context_counts_stay_short_and_never_round_up_to_full() {
        for (n, short) in [(0, "0"), (950, "950"), (126_431, "126k"), (999_499, "999k"),
            (999_500, "1M"), (1_000_000, "1M"), (1_250_000, "1.3M")] {
            assert_eq!(count(n), short);
        }
        assert_eq!(percent(1, 1_000), "<1%");
        assert_eq!(percent(0, 1_000), "0%");
        assert_eq!(percent(998, 1_000), "99%");
        assert_eq!(percent(1_000, 1_000), "100%");
    }

    #[test]
    fn a_choice_shows_until_a_new_reply_reports_its_model() {
        let usage = |model: &str, tokens| collie_protocol::chat::Usage {
            model: Some(model.into()), tokens: Some(tokens), window: None, effort: Some("low".into()),
        };
        let before = usage("claude-opus-5-6", 10);
        let mut c = Chat {
            chosen: Some(Chosen { model: "Haiku".into(), effort: Some("high".into()), before: before.clone() }),
            ..Default::default()
        };
        let chosen = Some(("Haiku".to_owned(), Some("High".to_owned())));
        assert_eq!(running(&c), chosen);
        c.usage = before;
        assert_eq!(running(&c), chosen, "The old history isn't a new reply");
        c.usage = usage("claude-haiku-5-5", 12);
        assert_eq!(running(&c), Some(("Haiku 5.5".into(), Some("Low".into()))));
    }

    #[test]
    fn a_limit_only_counts_for_the_model_it_was_asked_about() {
        let limit = Limit { model: "claude-opus-5-6".into(), window: Some(10), ..Default::default() };
        assert_eq!(limit.of(Some("claude-opus-5-6")), Some(10));
        assert_eq!(limit.of(Some("claude-haiku-5-5")), None);
        assert_eq!(limit.of(None), None);
    }
}
