//! Claude limits from the account usage API that Claude Code's `/usage` reads,
//! signed in with Claude Code's own login on this host.
//! Claude Code owns renewal and all writes to its login.
use super::{MAX, account, http, monthly, spend, window};
use crate::host;
use anyhow::{Context, Result, bail, ensure};
use axum::http::Method;
use serde_json::{Value, json};
use std::{fs, io::Read, os::unix::fs::OpenOptionsExt, path::PathBuf, time::Duration};
use zeroize::Zeroizing;

/// Rolling windows, in the order Claude Code lists them.
const WINDOWS: [(&str, &str, i64); 4] = [
    ("five_hour", "5h", 18000),
    ("seven_day", "7d", 604800),
    ("seven_day_sonnet", "7d Sonnet", 604800),
    ("seven_day_opus", "7d Opus", 604800),
];

pub(super) struct Expired;

fn config_dir() -> Result<PathBuf> {
    Ok(host::variable("CLAUDE_CONFIG_DIR").unwrap_or(host::home()?.join(".claude")))
}

/// Claude Code keeps its login in `.credentials.json` on Linux. On macOS it
/// uses the login keychain, under this name for the default config directory.
async fn credentials() -> Result<Option<Zeroizing<Vec<u8>>>> {
    let path = config_dir()?.join(".credentials.json");
    match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&path)
    {
        Ok(file) => {
            ensure!(file.metadata()?.is_file(), "Invalid Claude credentials");
            let mut bytes = Zeroizing::new(Vec::new());
            file.take(MAX).read_to_end(&mut bytes)?;
            return Ok(Some(bytes));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    if !cfg!(target_os = "macos") || host::variable("CLAUDE_CONFIG_DIR").is_some() {
        return Ok(None);
    }
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("/usr/bin/security")
            .args([
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-w",
            ])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("The keychain did not answer")??;
    let bytes = Zeroizing::new(output.stdout);
    Ok(output.status.success().then_some(bytes))
}

#[derive(serde::Deserialize)]
struct Login {
    #[serde(rename = "claudeAiOauth")]
    oauth: Option<Oauth>,
}

#[derive(serde::Deserialize)]
struct Oauth {
    #[serde(rename = "accessToken")]
    token: Option<String>,
    #[serde(rename = "expiresAt")]
    expires_ms: Option<i64>,
}

/// The access token, or `Expired` when Claude Code has to renew it first.
/// Only these two fields are kept; the refresh token is skipped unread.
fn token(raw: &[u8], now: i64) -> Result<std::result::Result<Zeroizing<String>, Expired>> {
    let login: Login = serde_json::from_slice(raw)?;
    let oauth = login
        .oauth
        .context("Claude Code has no account login on this host")?;
    let token = Zeroizing::new(oauth.token.unwrap_or_default());
    ensure!(
        !token.is_empty() && token.len() <= 8192,
        "Claude Code has no account login on this host"
    );
    if oauth.expires_ms.is_some_and(|ms| ms / 1000 <= now + 30) {
        return Ok(Err(Expired));
    }
    Ok(Ok(token))
}

fn seconds(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse::<jiff::Timestamp>().ok().map(|t| t.as_second()),
        _ => None,
    }
    .filter(|at| *at > 0)
}

/// The spend allowance in major units: (used, limit, currency).
fn allowance(data: &Value) -> Option<(f64, f64, String)> {
    let amount = |value: &Value| {
        let minor = value["amount_minor"].as_f64()?;
        let exponent = value["exponent"].as_i64().filter(|e| (0..=6).contains(e))?;
        Some(minor / 10f64.powi(exponent as i32))
    };
    let spend = &data["spend"];
    if spend["enabled"] == true {
        let limit = amount(&spend["limit"]).filter(|limit| *limit > 0.0)?;
        let used = amount(&spend["used"])?;
        let currency = spend["used"]["currency"]
            .as_str()
            .or(spend["limit"]["currency"].as_str())
            .unwrap_or("USD");
        return Some((used, limit, currency.into()));
    }
    let extra = &data["extra_usage"];
    if extra["is_enabled"] != true {
        return None;
    }
    let places = extra["decimal_places"]
        .as_i64()
        .filter(|d| (0..=6).contains(d))
        .unwrap_or(2);
    let scale = 10f64.powi(places as i32);
    let limit = extra["monthly_limit"]
        .as_f64()
        .filter(|limit| *limit > 0.0)?
        / scale;
    let used = extra["used_credits"].as_f64()? / scale;
    Some((
        used,
        limit,
        extra["currency"].as_str().unwrap_or("USD").into(),
    ))
}

/// Project the reply onto Collie's meters: rolling windows by percent and the
/// monthly spend allowance, if the plan has one.
pub(super) fn windows(data: &Value, now: i64, zone: &jiff::tz::TimeZone) -> Vec<Value> {
    let mut meters: Vec<_> = WINDOWS
        .iter()
        .filter_map(|(key, label, duration)| {
            let quota = &data[key];
            let reset = seconds(&quota["resets_at"])?;
            if reset <= now {
                return None;
            }
            window(
                label,
                &quota["utilization"],
                &json!(reset),
                Some(*duration),
                matches!(*key, "five_hour" | "seven_day"),
            )
        })
        .collect();
    if let Some((used, limit, currency)) = allowance(data)
        && let Some((reset, duration)) = monthly(now, zone)
    {
        let amounts = [json!({"used": used, "limit": limit, "unit": currency})];
        meters.extend(spend(
            "Monthly spend",
            used / limit,
            reset,
            duration,
            &amounts,
        ));
    }
    meters
}

pub(super) enum Reading {
    Account(Value),
    Missing,
    SignedOut,
    /// The account API asked Collie to slow down.
    Limited,
}

fn claude_command(path: &std::path::Path) -> Result<tokio::process::Command> {
    use std::process::Stdio;

    let mut command = tokio::process::Command::new(path);
    command
        .current_dir(host::home()?)
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    Ok(command)
}

async fn logged_in(path: &std::path::Path) -> Result<bool> {
    use tokio::io::AsyncReadExt;

    #[derive(serde::Deserialize)]
    struct Status {
        #[serde(rename = "loggedIn")]
        logged_in: bool,
    }

    let mut child = claude_command(path)?
        .args(["auth", "status", "--json"])
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut bytes = Zeroizing::new(Vec::new());
    child
        .stdout
        .take()
        .context("Missing Claude Code status")?
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(bytes.len() as u64 <= MAX, "Oversized Claude Code status");
    let exit = child.wait().await?;
    match (exit.code(), serde_json::from_slice::<Status>(&bytes).ok()) {
        (Some(0), Some(Status { logged_in: true })) => Ok(true),
        (Some(1), Some(Status { logged_in: false })) => Ok(false),
        _ => bail!("Could not verify Claude Code status"),
    }
}

async fn saved_token() -> Result<Option<Zeroizing<String>>> {
    let raw = credentials().await?.context("Claude Code login unavailable")?;
    Ok(token(&raw, jiff::Timestamp::now().as_second())?.ok())
}

/// Only an explicit signed-out status returns None. A successful command
/// can leave an expired token on disk, including when the host is offline.
async fn renew() -> Result<Option<Zeroizing<String>>> {
    let path = host::executable("claude").context("Claude Code unavailable")?;
    if !logged_in(&path).await? {
        return Ok(None);
    }
    if let Some(access) = saved_token().await? {
        return Ok(Some(access));
    }

    // Initialized profiles can skip renewal during auth status. Let the
    // same CLI run startup with an empty input stream and no saved session.
    let exit = claude_command(&path)?
        .args([
            "--safe-mode",
            "-p",
            "--no-session-persistence",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
        ])
        .status()
        .await?;
    ensure!(exit.success(), "Claude Code startup failed");
    let access = saved_token().await?.context("Claude Code login still expired")?;
    Ok(Some(access))
}

pub(super) async fn read() -> Result<Reading> {
    let Some(raw) = credentials().await? else {
        return Ok(Reading::Missing);
    };
    let previous = token(&raw, jiff::Timestamp::now().as_second())?.ok();
    drop(raw);
    if let Some(access) = &previous
        && let Some(reading) = fetch(access).await?
    {
        return Ok(reading);
    }

    let Some(renewed) = tokio::time::timeout(Duration::from_secs(5), renew())
        .await
        .context("Claude Code renewal timed out")??
    else {
        return Ok(Reading::SignedOut);
    };
    ensure!(
        previous.as_ref() != Some(&renewed),
        "Claude Code login unchanged"
    );
    fetch(&renewed)
        .await?
        .context("Claude Code login rejected after renewal")
}

/// Only a 401 requests renewal. Other failures use the normal cache policy.
async fn fetch(access: &str) -> Result<Option<Reading>> {
    let now = jiff::Timestamp::now().as_second();
    let origin = http::origin("COLLIE_CLAUDE_API_ORIGIN", "https://api.anthropic.com")?;
    let data = http::json(http::Call {
        method: Method::GET,
        url: format!("{origin}/api/oauth/usage"),
        token: access,
        headers: &[("anthropic-beta", "oauth-2025-04-20")],
        body: None,
    })
    .await;
    let data = match data {
        Ok(data) => data,
        Err(error)
            if error
                .downcast_ref::<http::Status>()
                .is_some_and(|s| s.0 == 401) =>
        {
            return Ok(None);
        }
        Err(error)
            if error
                .downcast_ref::<http::Status>()
                .is_some_and(|s| s.0 == 429) =>
        {
            return Ok(Some(Reading::Limited));
        }
        Err(error) => bail!(error),
    };
    let meters = windows(&data, now, &jiff::tz::TimeZone::system());
    Ok(Some(
        account("claude", meters, Some(now)).map_or(Reading::Missing, Reading::Account),
    ))
}

/// Collie used to read Claude's limits from a status-line hook. The account
/// API replaced it, so this removes the hook Collie installed and leaves any
/// other status line alone.
pub fn setup() -> Result<()> {
    let path = config_dir()?.join("settings.json");
    let path = match path.symlink_metadata() {
        Ok(_) => path.canonicalize()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("Claude usage comes from Claude Code's account login. No setup is needed.");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let mut settings: Value = serde_json::from_slice(&fs::read(&path)?)?;
    ensure!(
        settings.is_object(),
        "Claude settings are not a JSON object: {}",
        path.display()
    );
    let ours = settings["statusLine"]["command"]
        .as_str()
        .is_some_and(|command| command.contains(" record-claude "));
    if ours {
        settings
            .as_object_mut()
            .context("Claude settings are not a JSON object")?
            .remove("statusLine");
        let parent = path.parent().context("Missing settings directory")?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, &settings)?;
        std::io::Write::write_all(&mut temp, b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist(&path)?;
        println!(
            "Removed Collie's Claude status line. Claude usage now comes from Claude Code's account login."
        );
    } else {
        println!("Claude usage comes from Claude Code's account login. No setup is needed.");
    }
    Ok(())
}

/// Status lines installed by earlier releases still call this. It reads and
/// discards its input so Claude Code's status line stays quiet.
pub fn record(_root: &std::path::Path) {
    let _ = std::io::copy(&mut std::io::stdin().lock().take(MAX), &mut std::io::sink());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> jiff::tz::TimeZone {
        jiff::tz::TimeZone::get("America/Chicago").unwrap()
    }

    #[test]
    fn personal_windows_and_spend_allowances_become_meters() {
        let now = "2031-05-10T12:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second();
        let data = json!({
            "five_hour": {"utilization": 12.5, "resets_at": "2031-05-10T14:00:00Z"},
            "seven_day": {"utilization": 40.0, "resets_at": "2031-05-14T09:00:00+00:00"},
            "seven_day_opus": null,
            "seven_day_sonnet": {"utilization": 3, "resets_at": "2031-05-09T00:00:00Z"},
            "spend": {
                "enabled": true,
                "used": {"amount_minor": 1234, "currency": "USD", "exponent": 2},
                "limit": {"amount_minor": 5000, "currency": "USD", "exponent": 2},
            },
            "private": "request-id",
        });
        let rows = windows(&data, now, &zone());
        let labels: Vec<_> = rows
            .iter()
            .map(|row| row["label"].as_str().unwrap())
            .collect();
        assert_eq!(
            labels,
            ["5h", "7d", "Monthly spend"],
            "an expired window is dropped"
        );
        assert_eq!(rows[0]["used"], 12.5);
        assert_eq!(rows[0]["duration_seconds"], 18000);
        assert_eq!(rows[0]["account_wide"], true);
        assert_eq!(rows[1]["account_wide"], true);
        let scoped = windows(&json!({"seven_day_opus": {
            "utilization": 100, "resets_at": "2031-05-14T09:00:00+00:00"
        }}), now, &zone());
        assert_eq!(scoped[0]["account_wide"], false);
        let spent = &rows[2];
        assert!((spent["used"].as_f64().unwrap() - 24.68).abs() < 1e-9);
        assert_eq!(
            spent["amounts"],
            json!([{"used": 12.34, "limit": 50.0, "unit": "USD"}])
        );
        // The allowance resets at the start of next month on this host's clock.
        let reset = "2031-06-01T00:00:00-05:00"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second();
        let start = "2031-05-01T00:00:00-05:00"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second();
        assert_eq!(spent["resets_at"], reset);
        assert_eq!(spent["duration_seconds"], reset - start);
        assert!(!serde_json::to_string(&rows).unwrap().contains("request-id"));
    }

    #[test]
    fn older_spend_fields_and_disabled_allowances() {
        let now = 1_900_000_000;
        let legacy = json!({"extra_usage": {
            "is_enabled": true, "monthly_limit": 30000, "used_credits": 7500.0,
            "currency": "EUR", "decimal_places": 2,
        }});
        let rows = windows(&legacy, now, &zone());
        assert_eq!(
            rows[0]["amounts"],
            json!([{"used": 75.0, "limit": 300.0, "unit": "EUR"}])
        );
        assert_eq!(rows[0]["used"], 25.0);
        let off = json!({"spend": {"enabled": false}, "extra_usage": {"is_enabled": false, "monthly_limit": 100}});
        assert!(windows(&off, now, &zone()).is_empty());
        let unlimited = json!({"spend": {"enabled": true, "used": {"amount_minor": 1, "exponent": 2}, "limit": null}});
        assert!(windows(&unlimited, now, &zone()).is_empty());
    }

    #[test]
    fn logins_are_read_but_never_used_once_expired() {
        let now = 1_900_000_000;
        let login = |expires: i64| {
            json!({"claudeAiOauth": {"accessToken": "fixture-token", "expiresAt": expires * 1000}})
                .to_string()
        };
        let fresh = token(login(now + 3600).as_bytes(), now).unwrap();
        assert_eq!(fresh.ok().unwrap().as_str(), "fixture-token");
        assert!(token(login(now + 10).as_bytes(), now).unwrap().is_err());
        assert!(token(br#"{"claudeAiOauth": {}}"#, now).is_err());
        assert!(token(br#"{"other": 1}"#, now).is_err());
    }
}
