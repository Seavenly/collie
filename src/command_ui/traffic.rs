//! Manual measurements of the Android app's byte counters. Nothing is written
//! to preferences or sent to a server. A mark survives closing the dialog.
use crate::{
    State, theme,
    ui::{chrome_button, color, label, type_scale},
};
use rune::{El, col, el, row};

#[derive(Clone, Copy)]
struct Sample {
    bytes: u64,
    at: u64,
    ssh: [u64; 3],
    networks: [u64; 3],
}

// UID and SSH counters are process-wide. Keep just the user's starting
// point across Activity replacement, never persist it across process death.
#[cfg(all(target_os = "android", collie_webview))]
static START: std::sync::Mutex<Option<Sample>> = std::sync::Mutex::new(None);

#[derive(Default)]
pub(crate) struct Meter {
    mark: Option<Sample>,
    latest: Option<Sample>,
}

enum Action {
    Refresh,
    Start,
    Clear,
}

impl Meter {
    pub(super) fn available(&self) -> bool {
        // Data saver works even when Android cannot supply byte counters.
        cfg!(target_os = "android") || self.latest.is_some()
    }

    #[cfg(any(test, not(target_os = "android")))]
    fn record(&mut self, bytes: u64, at: u64, (ssh, networks): ([u64; 3], [u64; 3])) {
        let mut start = self.mark;
        self.sample(
            &mut start,
            Action::Refresh,
            Some(Sample {
                bytes,
                at,
                ssh,
                networks,
            }),
        );
    }

    pub(super) fn refresh(&mut self) {
        self.update(Action::Refresh);
    }

    fn toggle(&mut self) {
        self.update(if self.mark.is_some() {
            Action::Clear
        } else {
            Action::Start
        });
    }

    fn update(&mut self, action: Action) {
        #[cfg(all(target_os = "android", collie_webview))]
        {
            let reading = crate::android_host::network_sample().map(|(bytes, at)| {
                let (ssh, networks) = crate::ssh::traffic::totals();
                Sample {
                    bytes,
                    at,
                    ssh,
                    networks,
                }
            });
            self.sample(&mut START.lock().unwrap(), action, reading);
        }
        #[cfg(not(all(target_os = "android", collie_webview)))]
        {
            // Demo and gallery measurements are isolated per window.
            let mut start = self.mark;
            self.sample(&mut start, action, self.latest);
        }
    }

    fn sample(&mut self, start: &mut Option<Sample>, action: Action, reading: Option<Sample>) {
        match action {
            Action::Start => *start = reading,
            Action::Clear => *start = None,
            Action::Refresh => {
                // An unavailable counter can recover after a fold. A reset
                // invalidates both the saved mark and the displayed interval.
                if let (Some(now), Some(before)) = (reading, *start)
                    && (now.bytes < before.bytes || now.at < before.at)
                {
                    *start = None;
                }
            }
        }
        self.mark = *start;
        self.latest = reading;
    }

    fn average_per_minute(&self) -> Option<u64> {
        let start = self.mark?;
        let now = self.latest?;
        let elapsed = now.at.checked_sub(start.at)?;
        // Wait for a useful interval before extrapolating a burst.
        if elapsed < 30 {
            return None;
        }
        let bytes = now.bytes.checked_sub(start.bytes)?;
        let per_minute = (u128::from(bytes) * 60 + u128::from(elapsed / 2)) / u128::from(elapsed);
        Some(per_minute.min(u128::from(u64::MAX)) as u64)
    }

    fn change(&self) -> Option<String> {
        let start = self.mark?;
        let now = self.latest?;
        let elapsed = now.at.checked_sub(start.at)?;
        let delta = now.bytes.checked_sub(start.bytes)?;
        let time = match elapsed {
            0..60 => format!("{elapsed}s"),
            60..3600 => format!("{}m {}s", elapsed / 60, elapsed % 60),
            _ => format!("{}h {}m", elapsed / 3600, elapsed / 60 % 60),
        };
        Some(format!("{} in {time}", amount(delta)))
    }

    fn breakdown(&self, narrow: bool) -> Option<El> {
        let now = self.latest?;
        let start = self.mark.map_or([0; 3], |sample| sample.ssh);
        let networks = self.mark.map_or([0; 3], |sample| sample.networks);
        let period = if self.mark.is_some() {
            "this measurement"
        } else {
            "since app launch"
        };
        let counts = |labels: [&str; 3], values: [u64; 3], baseline: [u64; 3], tone| {
            let deltas = differences(values, baseline)?;
            let total: u128 = deltas.iter().map(|&value| u128::from(value)).sum();
            let mut columns = if narrow { col() } else { row() }.w_full().gap(6.0);
            for (title, bytes) in labels.into_iter().zip(deltas) {
                let count = amount(bytes);
                let fraction = bytes as f32 / total.max(1) as f32;
                let bar = el()
                    .w_full()
                    .h(3.)
                    .radius(1.5)
                    .a11y_hidden()
                    .fill(color(theme::BORDER))
                    .child(
                        el().key(format!("traffic-share-{title}"))
                            .w_frac(fraction)
                            .h(3.)
                            .radius(1.5)
                            .fill(color(tone)),
                    );
                let name = label(title).font(type_scale::metadata());
                let value = label(count)
                    .font(type_scale::result_title())
                    .color(color(theme::TEXT));
                let entry = if narrow {
                    col().w_full().child(
                        row()
                            .items_center()
                            .gap(4.)
                            .child(name.grow(1.))
                            .child(value.min_w(0.).wrap()),
                    )
                } else {
                    col()
                        .w(0.)
                        .grow(1.)
                        .min_w(0.)
                        .child(name.wrap_anywhere())
                        .child(value.wrap_anywhere())
                };
                columns = columns.child(entry.gap(3.).child(bar));
            }
            Some(columns)
        };
        Some(
            col()
                .key("data-ssh")
                .w_full()
                .gap(6.0)
                .child(label(format!("SSH · {period}")).color(color(theme::TEXT)).wrap())
                .child(counts(["Rex", "Collie", "Updates"], now.ssh, start, theme::IRIS)?)
                .child(counts(["Metered", "Unmetered", "Unknown"], now.networks, networks, theme::LINK)?
                    .key("data-networks")
                    .help("Unknown includes background traffic while Android is not reporting the network type.")),
        )
    }

    pub(super) fn view(&self, narrow: bool) -> Option<El> {
        if self.latest.is_none() && self.mark.is_none() {
            return None;
        }
        let summary = match (self.latest, self.average_per_minute()) {
            (_, Some(rate)) => format!("All networks · {} per minute on average", amount(rate)),
            (Some(now), _) => format!("All networks · {} since device restart", amount(now.bytes)),
            (None, _) => "Counters unavailable".into(),
        };
        let measuring = self.mark.is_some();
        let detail = self.change().unwrap_or_else(|| {
            if measuring {
                "Refresh to try again".into()
            } else {
                "Measure usage".into()
            }
        });
        Some(
            col()
                .w_full()
                .gap(4.0)
                .child(crate::ui::divider())
                .children(self.breakdown(narrow))
                .child(crate::ui::divider())
                .child(label(summary).key("data-summary").wrap())
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .flex_wrap()
                        .gap(6.0)
                        .child(
                            label(detail)
                                .key("data-change")
                                .role("status")
                                .w(94.0)
                                .min_w(94.0)
                                .grow(1.0)
                                .wrap(),
                        )
                        .child(actions(measuring)),
                ),
        )
    }
}

fn actions(measuring: bool) -> El {
    row()
        .gap(6.0)
        .child(
            chrome_button(
                "data-measure",
                if measuring { "Clear" } else { "Start" },
                false,
                |s: &mut State, _| {
                    s.command.traffic.toggle();
                },
            )
            .h(44.0)
            .min_w(56.0)
            .label(if measuring {
                "Clear traffic measurement"
            } else {
                "Start measuring Collie network usage"
            }),
        )
        .child(
            chrome_button("data-refresh", "Refresh", false, |s: &mut State, _| {
                s.command.traffic.refresh();
            })
            .h(44.0)
            .label("Refresh Collie network usage"),
        )
}

// Service totals and network totals describe the same traffic. Compare each
// value only against its own group, never against the device-lifetime counter.
fn differences(values: [u64; 3], start: [u64; 3]) -> Option<[u64; 3]> {
    Some([
        values[0].checked_sub(start[0])?,
        values[1].checked_sub(start[1])?,
        values[2].checked_sub(start[2])?,
    ])
}

pub(crate) fn amount(bytes: u64) -> String {
    let (divisor, unit) = match bytes {
        0..1000 => return format!("{bytes} B"),
        1000..1_000_000 => (1_000.0, "KB"),
        1_000_000..1_000_000_000 => (1_000_000.0, "MB"),
        _ => (1_000_000_000.0, "GB"),
    };
    format!("{:.1} {unit}", bytes as f64 / divisor)
}

#[cfg(not(target_os = "android"))]
pub(crate) fn fixture(s: &mut State, bytes: u64, at: u64) {
    assert!(s.demo);
    let delta = bytes.saturating_sub(128_600_000);
    s.command.traffic.record(
        bytes,
        at,
        (
            [100_000 + delta / 2, 30_000 + delta / 4, 0],
            [10_000 + delta / 8, 100_000 + delta / 2, 20_000 + delta / 8],
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measure_group_from_mark_or_reject_any_reset() {
        assert_eq!(differences([10, 30, 90], [10, 10, 20]), Some([0, 20, 70]));
        assert_eq!(differences([0; 3], [0; 3]), Some([0; 3]));
        assert_eq!(differences([10, 9, 90], [10, 10, 20]), None);
    }

    #[test]
    fn averages_use_the_whole_sample_and_ignore_short_bursts_and_resets() {
        let mut meter = Meter::default();
        meter.record(20, 10, ([0; 3], [0; 3]));
        meter.mark = meter.latest;
        meter.record(100_020, 39, ([0; 3], [0; 3]));
        assert_eq!(meter.average_per_minute(), None);
        meter.record(100_020, 40, ([0; 3], [0; 3]));
        assert_eq!(meter.average_per_minute(), Some(200_000));
        meter.record(400_020, 220, ([0; 3], [0; 3]));
        assert_eq!(meter.average_per_minute(), Some(114_286));
        meter.record(0, 221, ([0; 3], [0; 3]));
        assert_eq!(meter.average_per_minute(), None);
    }

    #[test]
    fn period_counters_recover_from_missing_read_and_reject_resets() {
        let mut meter = Meter::default();
        meter.record(2_100_000_000, 12, ([0; 3], [0; 3]));
        meter.mark = meter.latest;
        meter.record(2_100_000_108, 42, ([0; 3], [0; 3]));
        assert_eq!(meter.change().as_deref(), Some("108 B in 30s"));
        meter.latest = None;
        assert_eq!(meter.change(), None);
        meter.record(2_100_002_500, 132, ([0; 3], [0; 3]));
        assert_eq!(meter.change().as_deref(), Some("2.5 KB in 2m 0s"));
        meter.record(2_100_002_500, 1, ([0; 3], [0; 3]));
        assert!(meter.mark.is_none());
        meter.mark = meter.latest;
        meter.record(1, 180, ([0; 3], [0; 3]));
        assert!(meter.mark.is_none());
    }

    #[test]
    fn a_recreated_screen_keeps_the_measurement_until_cleared() {
        let mut previous = Meter::default();
        let mut start = None;
        previous.sample(
            &mut start,
            Action::Start,
            Some(Sample {
                bytes: 30,
                at: 10,
                ssh: [10, 20, 0],
                networks: [20, 10, 0],
            }),
        );
        let mut current = Meter::default();
        current.sample(&mut start, Action::Refresh, None);
        assert!(current.mark.is_some());
        current.sample(
            &mut start,
            Action::Refresh,
            Some(Sample {
                bytes: 130,
                at: 70,
                ssh: [60, 70, 0],
                networks: [60, 70, 0],
            }),
        );
        assert_eq!(current.change().as_deref(), Some("100 B in 1m 0s"));
        current.sample(&mut start, Action::Clear, None);
        let mut reopened = Meter::default();
        reopened.sample(&mut start, Action::Refresh, None);
        assert!(reopened.mark.is_none());
    }
}
