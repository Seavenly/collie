use super::{MAX, http, seconds, spend, window};
use crate::host;
use anyhow::{Context, Result, ensure};
use axum::http::Method;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdout, Command},
};
use zeroize::Zeroizing;

/// A number Codex may send as a JSON number or a decimal string.
fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n: &f64| n.is_finite() && *n >= 0.0)
}

/// A business plan's monthly allowance, reported in credits rather than as
/// rolling windows: (used, limit, reset).
fn allowance(result: &Value) -> Option<(f64, f64, i64)> {
    let limits = &result["rateLimits"]["individualLimit"];
    let limits = if limits.is_object() {
        limits
    } else {
        &result["rateLimitsByLimitId"]["codex"]["individualLimit"]
    };
    if limits["unit"] != "credit" {
        return None;
    }
    let limit = number(&limits["limit"]).filter(|limit| *limit > 0.0)?;
    Some((
        number(&limits["used"])?,
        limit,
        seconds(&limits["resetsAt"])?,
    ))
}

/// Codex meters from an `account/rateLimits/read` result: rolling windows by
/// percent, then the credit allowance. `rate` prices a credit in dollars when
/// the account reported one; credits are always shown.
pub(super) fn meters(result: &Value, rate: Option<f64>) -> Vec<Value> {
    let mut meters = windows(result);
    if let Some((used, limit, reset)) = allowance(result)
        && let Some(start) = month_before(reset)
    {
        let mut amounts = Vec::new();
        if let Some(rate) = rate {
            amounts.push(json!({"used": used * rate, "limit": limit * rate, "unit": "USD"}));
        }
        amounts.push(json!({"used": used, "limit": limit, "unit": "credits"}));
        meters.extend(spend(
            "Monthly spend",
            used / limit,
            reset,
            reset - start,
            &amounts,
        ));
    }
    meters
}

/// Codex's allowance resets on a calendar boundary in UTC.
fn month_before(reset: i64) -> Option<i64> {
    use jiff::ToSpan;
    let at = jiff::Timestamp::from_second(reset)
        .ok()?
        .to_zoned(jiff::tz::TimeZone::UTC);
    Some(at.checked_sub(1.month()).ok()?.timestamp().as_second())
}

fn windows(result: &Value) -> Vec<Value> {
    let mut buckets: Vec<_> = match result["rateLimitsByLimitId"].as_object() {
        Some(map) if !map.is_empty() => map.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        _ => vec![("codex", &result["rateLimits"])],
    };
    buckets.sort_by_key(|(key, _)| (*key != "codex", *key));
    let mut meters = Vec::new();
    for (key, limits) in buckets {
        let title = limits["limitName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_else(|| key.to_owned());
        for (kind, label) in [("primary", "Primary"), ("secondary", "Secondary")] {
            let values = &limits[kind];
            let minutes = seconds(&values["windowDurationMins"]);
            let mut name = match minutes {
                Some(m) if m % 1440 == 0 => format!("{}d", m / 1440),
                Some(m) if m % 60 == 0 => format!("{}h", m / 60),
                Some(m) => format!("{m}m"),
                None => label.into(),
            };
            if key != "codex" {
                name = format!("{} · {name}", title.chars().take(80).collect::<String>());
            }
            if let Some(meter) = window(
                &name,
                &values["usedPercent"],
                &values["resetsAt"],
                minutes.and_then(|m| m.checked_mul(60)),
            ) {
                meters.push(meter);
                if meters.len() == 24 {
                    return meters;
                }
            }
        }
    }
    meters
}

async fn receive(stdout: &mut BufReader<ChildStdout>, id: i64) -> Result<Value> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut *stdout)
            .take(MAX + 1)
            .read_until(b'\n', &mut line)
            .await?;
        ensure!(
            size <= MAX as usize && line.last() == Some(&b'\n'),
            "Missing Codex response"
        );
        let mut message: Value = serde_json::from_slice(&line)?;
        if message["id"] == id {
            ensure!(message["result"].is_object(), "Invalid Codex response");
            return Ok(message["result"].take());
        }
    }
}

/// A cold `codex app-server` usually answers within a second or two, but it
/// can stall for several seconds while the host is busy.
const START: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub(super) struct Slow;
impl std::fmt::Display for Slow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codex did not report its limits within {START:?}")
    }
}
impl std::error::Error for Slow {}

pub(super) async fn read(program: PathBuf) -> Result<Value> {
    let mut process = Command::new(program)
        .args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "features.daemon_auto_start=false",
        ])
        .current_dir(host::home()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = process.stdin.take().context("Missing Codex input")?;
    let mut stdout = BufReader::new(process.stdout.take().context("Missing Codex output")?);
    let result=tokio::time::timeout(START,async{
        let init=json!({"method":"initialize","id":1,"params":{"clientInfo":{"name":"collie","version":"1.0"}}});
        stdin.write_all(format!("{init}\n").as_bytes()).await?;
        receive(&mut stdout,1).await.context("Codex did not start its app server")?;
        stdin.write_all(br#"{"method":"initialized"}
{"method":"account/rateLimits/read","id":2}
"#).await?;
        receive(&mut stdout,2).await.context("Codex did not report its limits")
    }).await;
    let _ = process.kill().await;
    result.map_err(|_| Slow)?
}

fn codex_home() -> Result<PathBuf> {
    Ok(host::variable("CODEX_HOME").unwrap_or(host::home()?.join(".codex")))
}

fn read_limited(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "Invalid Codex login");
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The newest Codex threads on this host, from their rollout file names.
fn recent_threads(home: &Path, count: usize) -> Vec<String> {
    let mut found = Vec::new();
    let mut directories = vec![home.join("sessions")];
    // Sessions nest by year, month and day; walk the newest branches first.
    while let Some(directory) = directories.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        let mut names: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        names.sort();
        for path in names {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if path.is_dir() {
                directories.push(path);
            } else if let Some(stem) = name
                .strip_prefix("rollout-")
                .and_then(|n| n.strip_suffix(".jsonl"))
                && stem.len() >= 36
                && let Ok(id) = uuid::Uuid::parse_str(&stem[stem.len() - 36..])
            {
                found.push((name.to_owned(), id.to_string()));
            }
        }
        // Directories are pushed oldest first, so the newest is read first and
        // every later one is older than what has been found.
        if found.len() >= count {
            break;
        }
    }
    found.sort();
    found
        .into_iter()
        .rev()
        .take(count)
        .map(|(_, id)| id)
        .collect()
}

/// The ratio of dollars to credits in a usage estimate, if it has both.
pub(super) fn ratio(estimate: &Value) -> Option<f64> {
    let (mut dollars, mut credits) = (0.0, 0.0);
    for thread in estimate["threads"].as_array()? {
        let (Some(usd), Some(units)) = (
            number(&thread["estimated_usage_usd_micros"]),
            number(&thread["estimated_usage_credits_micros"]),
        ) else {
            continue;
        };
        dollars += usd;
        credits += units;
    }
    (credits > 0.0 && dollars > 0.0).then_some(dollars / credits)
}

/// What a credit costs this account, from ChatGPT's own usage estimate for its
/// recent threads. Never stored: the price belongs to the account's agreement.
pub(super) async fn rate() -> Result<Option<f64>> {
    let home = codex_home()?;
    let raw = match read_limited(&home.join("auth.json")) {
        Ok(raw) => raw,
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    #[derive(serde::Deserialize)]
    struct Login {
        tokens: Option<Tokens>,
    }
    #[derive(serde::Deserialize)]
    struct Tokens {
        access_token: Option<String>,
        account_id: Option<String>,
    }
    // Only the access token and account are kept; other fields are skipped.
    let tokens = serde_json::from_slice::<Login>(&raw)?.tokens;
    let Some(Tokens {
        access_token: Some(token),
        account_id: Some(account),
    }) = tokens
    else {
        return Ok(None);
    };
    let token = Zeroizing::new(token);
    let threads = recent_threads(&home, 5);
    if threads.is_empty() {
        return Ok(None);
    }
    let origin = http::origin("COLLIE_CHATGPT_API_ORIGIN", "https://chatgpt.com")?;
    let estimate = http::json(http::Call {
        method: Method::POST,
        url: format!("{origin}/backend-api/wham/usage/thread_usage/query"),
        token: &token,
        headers: &[("ChatGPT-Account-Id", &account)],
        body: Some(json!({"thread_ids": threads})),
    })
    .await?;
    Ok(ratio(&estimate))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn buckets_keep_codex_first_and_limit_public_fields() {
        let rows = windows(&json!({"rateLimitsByLimitId":{
            "a":{"limitName":" Model   A ","primary":{"usedPercent":false},"secondary":{"usedPercent":12.5,"windowDurationMins":20,"resetsAt":-1}},
            "codex":{"primary":{"usedPercent":100,"windowDurationMins":1440,"private":"secret"},"secondary":{"usedPercent":101}}
        }}));
        assert_eq!(
            rows,
            vec![
                json!({"label":"1d","used":100,"duration_seconds":86400,"resets_at":null}),
                json!({"label":"Model A · 20m","used":12.5,"duration_seconds":1200,"resets_at":null})
            ]
        );
    }

    fn business(used: &str) -> Value {
        // Sample figures only; real allowances and prices belong to an account.
        json!({"rateLimits": {"primary": null, "secondary": null, "individualLimit": {
            "unit": "credit", "limit": "2000", "used": used, "remainingPercent": 75,
            "resetsAt": 1_950_000_000,
        }}})
    }

    #[test]
    fn credit_allowances_show_credits_and_priced_dollars() {
        let rows = meters(&business("500.5"), Some(0.25));
        assert_eq!(rows.len(), 1);
        let spent = &rows[0];
        assert_eq!(spent["label"], "Monthly spend");
        assert!((spent["used"].as_f64().unwrap() - 25.025).abs() < 1e-9);
        assert_eq!(
            spent["amounts"],
            json!([
                {"used": 125.125, "limit": 500.0, "unit": "USD"},
                {"used": 500.5, "limit": 2000.0, "unit": "credits"},
            ])
        );
        assert_eq!(spent["resets_at"], 1_950_000_000);
        // The allowance runs for the calendar month before its reset, in UTC.
        let start = month_before(1_950_000_000).unwrap();
        assert_eq!(spent["duration_seconds"], 1_950_000_000 - start);
        let reset = jiff::Timestamp::from_second(1_950_000_000)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        let began = jiff::Timestamp::from_second(start)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        assert_eq!((began.day(), began.hour()), (reset.day(), reset.hour()));
        // Without a price, credits still show.
        assert_eq!(
            meters(&business("10"), None)[0]["amounts"],
            json!([{"used": 10.0, "limit": 2000.0, "unit": "credits"}])
        );
        // Plans with rolling windows keep them, and other units are not credits.
        let mut other = business("10");
        other["rateLimits"]["individualLimit"]["unit"] = json!("token");
        assert!(meters(&other, Some(1.0)).is_empty());
    }

    #[test]
    fn a_credit_price_comes_from_the_accounts_own_estimates() {
        let estimate = json!({"threads": [
            {"estimated_usage_credits_micros": 4_000_000, "estimated_usage_usd_micros": 1_000_000},
            {"estimated_usage_credits_micros": 8_000_000, "estimated_usage_usd_micros": 2_000_000},
            {"estimated_usage_credits_micros": null},
        ]});
        assert_eq!(ratio(&estimate), Some(0.25));
        assert_eq!(ratio(&json!({"threads": []})), None);
        assert_eq!(
            ratio(
                &json!({"threads": [{"estimated_usage_credits_micros": 0, "estimated_usage_usd_micros": 0}]})
            ),
            None
        );
    }

    #[test]
    fn recent_threads_come_from_the_newest_rollouts() {
        let home = tempfile::tempdir().unwrap();
        let ids = [
            (
                "2030/12/31",
                "rollout-2030-12-31T09-00-00-00000000-0000-4000-8000-000000000001.jsonl",
            ),
            (
                "2031/01/02",
                "rollout-2031-01-02T08-00-00-00000000-0000-4000-8000-000000000002.jsonl",
            ),
            (
                "2031/01/02",
                "rollout-2031-01-02T09-00-00-00000000-0000-4000-8000-000000000003.jsonl",
            ),
            ("2031/01/02", "notes.txt"),
        ];
        for (day, name) in ids {
            let directory = home.path().join("sessions").join(day);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(name), "").unwrap();
        }
        assert_eq!(
            recent_threads(home.path(), 2),
            [
                "00000000-0000-4000-8000-000000000003",
                "00000000-0000-4000-8000-000000000002",
            ]
        );
        assert_eq!(recent_threads(home.path(), 5).len(), 3);
        assert!(recent_threads(&home.path().join("missing"), 5).is_empty());
    }
}
