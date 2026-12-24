//! Project only the public quota fields. Never expose provider diagnostics,
//! request IDs, logins or arbitrary data from a provider reply.
mod claude;
mod codex;
mod http;
use crate::{Service, host, snapshot};
use axum::{
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
pub use claude::{record, setup};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const MAX: u64 = 1024 * 1024;
/// How long a credit price holds before it is read again, and how long to wait
/// after a failed read.
const RATE_FOR: Duration = Duration::from_secs(6 * 3600);
const RATE_RETRY: Duration = Duration::from_secs(15 * 60);

fn seconds(n: &Value) -> Option<i64> {
    n.as_i64().filter(|n| *n > 0)
}

fn window(label: &str, used: &Value, reset: &Value, duration: Option<i64>) -> Option<Value> {
    if !(0.0..=100.0).contains(&used.as_f64()?) {
        return None;
    }
    Some(json!({"label":label,"used":used,"resets_at":seconds(reset),"duration_seconds":duration}))
}

/// A spend allowance: the meter shows the share used, capped at 100%, and
/// `amounts` carry what was spent of what is allowed in each unit.
fn spend(
    label: &str,
    fraction: f64,
    reset: i64,
    duration: i64,
    amounts: &[Value],
) -> Option<Value> {
    if !fraction.is_finite() || fraction < 0.0 || duration <= 0 {
        return None;
    }
    let used = (fraction * 100.0).min(100.0);
    Some(json!({
        "label": label, "used": used, "resets_at": seconds(&json!(reset)),
        "duration_seconds": duration, "amounts": amounts,
    }))
}

/// The end of the calendar month containing `now` in `zone`, and its length.
fn monthly(now: i64, zone: &jiff::tz::TimeZone) -> Option<(i64, i64)> {
    use jiff::ToSpan;
    let today = jiff::Timestamp::from_second(now)
        .ok()?
        .to_zoned(zone.clone());
    let start = today.first_of_month().ok()?.start_of_day().ok()?;
    let end = start.checked_add(1.month()).ok()?;
    let (start, end) = (start.timestamp().as_second(), end.timestamp().as_second());
    Some((end, end - start))
}

fn account(provider: &str, windows: Vec<Value>, captured: Option<i64>) -> Option<Value> {
    (!windows.is_empty())
        .then(|| json!({"provider":provider,"label":"","windows":windows,"captured_at":captured}))
}

#[derive(Default)]
struct Codex {
    account: Option<Value>,
    rate: Option<(f64, Instant)>,
    rate_tried: Option<Instant>,
}

#[derive(Default)]
struct Claude {
    account: Option<Value>,
    /// After the account API asks Collie to slow down, keep the last reading
    /// and leave the API alone until this time, even on a manual refresh.
    quiet_until: Option<Instant>,
}

#[derive(Default)]
struct Cache {
    last: Option<Instant>,
    codex: Codex,
    claude: Claude,
    messages: Vec<&'static str>,
}

#[derive(Default)]
pub(crate) struct Reader(Mutex<Cache>);

/// How long to leave the Claude account API alone after it limits Collie.
const CLAUDE_QUIET: Duration = Duration::from_secs(5 * 60);

impl Codex {
    /// A credit price, read again once it is old and not retried too soon.
    async fn rate(&mut self) -> Option<f64> {
        let now = Instant::now();
        let fresh = self
            .rate
            .filter(|(_, at)| now.duration_since(*at) < RATE_FOR);
        let waiting = self
            .rate_tried
            .is_some_and(|at| now.duration_since(at) < RATE_RETRY);
        if fresh.is_none() && !waiting {
            self.rate_tried = Some(now);
            match codex::rate().await {
                Ok(Some(rate)) => self.rate = Some((rate, now)),
                Ok(None) => {}
                Err(error) => eprintln!("Codex credit price unavailable: {error:#}"),
            }
        }
        self.rate.map(|(rate, _)| rate)
    }

    async fn read(&mut self) -> Option<&'static str> {
        let Some(program) = host::executable("codex") else {
            self.account = None;
            return None;
        };
        // Keep the last reading when a refresh fails.
        let started = Instant::now();
        let result = match codex::read(program).await {
            Ok(result) => result,
            Err(error) => {
                eprintln!(
                    "Codex usage failed after {:.1?}: {error:#}",
                    started.elapsed()
                );
                return Some(if error.is::<codex::Slow>() {
                    "Codex took too long to report usage on this host. Refresh to try again."
                } else {
                    "Could not refresh Codex usage from this host."
                });
            }
        };
        let rate = if codex::meters(&result, None)
            .iter()
            .any(|m| m["amounts"].is_array())
        {
            self.rate().await
        } else {
            None
        };
        let now = jiff::Timestamp::now().as_second();
        self.account = account("codex", codex::meters(&result, rate), Some(now));
        None
    }
}

impl Claude {
    async fn read(&mut self) -> Option<&'static str> {
        const LIMITED: &str =
            "Claude is limiting usage checks. Collie will check again in a few minutes.";
        if self.quiet_until.is_some_and(|until| Instant::now() < until) {
            return Some(LIMITED);
        }
        match claude::read().await {
            Ok(claude::Reading::Account(account)) => self.account = Some(account),
            Ok(claude::Reading::Missing) => self.account = None,
            Ok(claude::Reading::Expired) => {
                self.account = None;
                return Some(
                    "Claude Code's sign-in on this host has expired. Use Claude Code to renew it.",
                );
            }
            Ok(claude::Reading::Limited) => {
                eprintln!("Claude usage: the account API limited Collie; pausing checks");
                self.quiet_until = Some(Instant::now() + CLAUDE_QUIET);
                return Some(LIMITED);
            }
            Err(error) => {
                eprintln!("Claude usage failed: {error:#}");
                return Some("Could not refresh Claude usage from this host.");
            }
        }
        None
    }
}

impl Reader {
    async fn current(&self, force: bool) -> (Vec<Value>, Option<String>) {
        let requested = Instant::now();
        let mut cache = self.0.lock().await;
        let ttl = Duration::from_secs(if cache.messages.is_empty() { 45 } else { 15 });
        let reuse = cache.last.is_some_and(|last| {
            requested <= last || (!force && requested.duration_since(last) < ttl)
        });
        if !reuse {
            // A slow provider must not hold up the other one.
            let Cache { codex, claude, .. } = &mut *cache;
            let (codex, claude) = tokio::join!(codex.read(), claude.read());
            cache.messages = codex.into_iter().chain(claude).collect();
            cache.last = Some(Instant::now());
        }
        let accounts = cache
            .codex
            .account
            .iter()
            .chain(&cache.claude.account)
            .cloned()
            .collect();
        let message = (!cache.messages.is_empty()).then(|| cache.messages.join(" "));
        (accounts, message)
    }
}

pub(crate) async fn get(service: &Service, headers: &HeaderMap) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let refresh = headers.get_all(header::CACHE_CONTROL).iter().any(|v| {
        v.to_str()
            .unwrap_or_default()
            .split(',')
            .any(|p| p.trim().eq_ignore_ascii_case("no-cache"))
    });
    let (accounts, message) = service.usage.current(refresh).await;
    snapshot::response(
        json!({"accounts":accounts,"message":message})
            .to_string()
            .into_bytes(),
        headers,
        snapshot::Representation::Legacy,
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month_runs_from_its_first_midnight_to_the_next() {
        let zone = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
        let now = "2031-03-15T12:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second();
        let (end, length) = monthly(now, &zone).unwrap();
        let start = "2031-03-01T00:00:00+01:00"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second();
        // March in Berlin loses an hour to daylight saving time.
        assert_eq!(
            end,
            "2031-04-01T00:00:00+02:00"
                .parse::<jiff::Timestamp>()
                .unwrap()
                .as_second()
        );
        assert_eq!(length, end - start);
        assert_eq!(length, 31 * 86400 - 3600);
    }

    #[test]
    fn spend_caps_the_meter_but_keeps_the_amounts() {
        let amounts = [json!({"used": 130.0, "limit": 100.0, "unit": "USD"})];
        let over = spend("Monthly spend", 1.3, 2_000_000_000, 86400, &amounts).unwrap();
        assert_eq!(over["used"], 100.0);
        assert_eq!(over["amounts"][0]["used"], 130.0);
        assert!(spend("Monthly spend", f64::NAN, 1, 1, &[]).is_none());
        assert!(spend("Monthly spend", 0.5, 1, 0, &[]).is_none());
    }
}
