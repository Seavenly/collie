use crate::{commands, provider};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{path::Path, sync::LazyLock};
use url::Url;

static SHORT: LazyLock<Regex> = LazyLock::new(|| Regex::new("^#?([1-9][0-9]{0,9})$").unwrap());
static WEB: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:https://)?(?:www\.)?github\.com/").unwrap());
static PR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([^/]+/[^/]+)/pulls?/([1-9][0-9]{0,9})(?:/.*)?$").unwrap());

fn repo(remote: &str) -> Option<String> {
    let path = if remote.to_ascii_lowercase().starts_with("git@github.com:") {
        remote.split_once(':')?.1
    } else {
        let url = Url::parse(remote).ok()?;
        if !matches!(url.scheme(), "ssh" | "https" | "git")
            || !url.host_str()?.eq_ignore_ascii_case("github.com")
        {
            return None;
        }
        remote
            .split_once("://")?
            .1
            .split_once('/')?
            .1
            .split(['?', '#'])
            .next()?
    }
    .trim_matches('/');
    Some(path.strip_suffix(".git").unwrap_or(path).to_owned())
}

pub(crate) async fn origin(cwd: &Path) -> Option<String> {
    let bytes = provider::read(
        "git",
        &["remote", "get-url", "origin"],
        Some(cwd),
        4096,
        2,
        false,
    )
    .await
    .ok()?;
    let repo = repo(std::str::from_utf8(&bytes).ok()?.trim())?;
    commands::coordinate(&format!("{repo}#1"))?;
    Some(repo)
}

pub fn short(value: &str) -> bool {
    SHORT.is_match(value.trim())
}

pub async fn parse(value: &str, cwd: Option<&Path>) -> Result<String> {
    ensure!(
        value.chars().count() <= 1024,
        "Enter a GitHub pull request URL or owner/repository#number."
    );
    let input = value.trim();
    let key = if let Some(parts) = SHORT.captures(input) {
        let origin = match cwd {
            Some(path) => origin(path).await,
            None => None,
        }
        .context("This terminal has no GitHub origin. Use owner/repository#number.")?;
        format!("{origin}#{}", &parts[1])
    } else if let Some(prefix) = WEB.find(input) {
        let path = input[prefix.end()..]
            .split(['?', '#'])
            .next()
            .unwrap_or_default();
        PR.captures(path)
            .and_then(|c| commands::coordinate(&format!("{}#{}", &c[1], &c[2])))
            .context("Enter a GitHub pull request URL.")?
    } else {
        input.to_owned()
    };
    let key =
        commands::coordinate(&key).context("Enter a pull request as owner/repository#number.")?;
    let (name, number) = key.rsplit_once('#').unwrap();
    ensure!(
        !matches!(name.split_once('/').unwrap().1, "." | "..") && number.parse::<i32>().is_ok(),
        "Enter a valid GitHub pull request coordinate."
    );
    Ok(key)
}

pub fn default_note(pr: &str, condition: &str) -> Option<String> {
    let action = match condition {
        "approval" => "Approval on",
        "merge" => "Merge of",
        "change" => "Activity on",
        _ => return None,
    };
    Some(format!("{action} #{}", pr.rsplit_once('#')?.1))
}
