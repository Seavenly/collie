//! Local Chat commands. Parse into an editable preview, never shell text.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};

pub const COMMANDS: [(&str, &str); 6] = [
    ("collie-workflows", "Open the workflow catalog"),
    ("trails", "Open Trails in Collie"),
    ("trail-review", "Review a pull request"),
    ("trail-feature", "Build a feature in a new worktree"),
    ("trail-epic", "Plan and run an epic"),
    (
        "trail-research",
        "Investigate a question and challenge the findings",
    ),
];

fn words(s: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    for ch in s.chars() {
        if escaped {
            word.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            started = true;
            continue;
        }
        if let Some(mark) = quote {
            if ch == mark {
                quote = None;
            } else {
                word.push(ch)
            }
        } else if matches!(ch, '\'' | '"')
            && (word.is_empty() || word.starts_with("--") && word.ends_with('='))
        {
            quote = Some(ch);
            started = true
        } else if ch.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut word));
                started = false
            }
        } else {
            word.push(ch);
            started = true;
        }
    }
    ensure!(
        quote.is_none() && !escaped,
        "Finish the quoted text or escape."
    );
    if started {
        args.push(word)
    }
    Ok(args)
}
pub fn command(text: &str) -> Option<&'static str> {
    let head = text.split_whitespace().next()?.strip_prefix('/')?;
    COMMANDS.iter().find(|v| v.0 == head).map(|v| v.0)
}

pub fn parse(text: &str, cwd: &str) -> Result<V> {
    let name = command(text).context("Unknown Trails command")?;
    let mut tokens = words(text)?.into_iter().skip(1).peekable();
    let mut kind = name.strip_prefix("trail-").unwrap_or("");
    if kind.is_empty() {
        if let Some(next) = tokens.peek() {
            kind = match next.as_str() {
                "review" => "review",
                "feature" => "feature",
                "epic" => "epic",
                "research" => "research",
                "help" | "--help" => return Ok(json!({"help":true})),
                _ => bail!("Choose review, feature, epic or research."),
            };
            tokens.next();
        } else if name == "trails" {
            return Ok(json!({"workspace":true}));
        } else {
            return Ok(json!({}));
        }
    }
    let mut q = json!({"kind":kind});
    if kind == "feature" {
        q["repo"] = json!(cwd)
    }
    if kind == "review" {
        q["program"] = json!("full");
        q["review"] = json!({})
    }
    let mut args = vec![];
    while let Some(token) = tokens.next() {
        if token == "--" {
            args.extend(tokens);
            break;
        }
        if token == "--help" || token == "help" && args.is_empty() {
            q["help"] = json!(true);
            continue;
        }
        let Some(option) = token.strip_prefix("--") else {
            args.push(token);
            continue;
        };
        let (flag, inline) = option
            .split_once('=')
            .map_or((option, None), |(a, b)| (a, Some(b)));
        let mut take = || -> Result<String> {
            let value = inline
                .map(str::to_owned)
                .or_else(|| tokens.next())
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .with_context(|| format!("Supply a value for --{flag}"))?;
            Ok(value)
        };
        let key = flag.replace('-', "_");
        let key = key.as_str();
        let checked = || -> Result<V> {
            ensure!(inline.is_none(), "Use --{flag} without a value");
            Ok(json!(true))
        };
        match (kind, flag) {
            (_, "profile") | ("review" | "feature" | "epic", "repo") => q[key] = json!(take()?),
            ("research", "mode") => {
                let mode = take()?;
                ensure!(
                    matches!(mode.as_str(), "for" | "up_to" | "by"),
                    "Use --mode for, up_to or by"
                );
                q[key] = json!(mode);
            }
            ("research", "lead") => {
                let lead = take()?;
                ensure!(
                    matches!(lead.as_str(), "fresh" | "resumed"),
                    "Use --lead fresh or resumed"
                );
                q[key] = json!(lead);
            }
            ("research", "deadline" | "seconds") => {
                let n = take()?.parse::<u64>()?;
                ensure!(n > 0, "Use a positive value for --{flag}");
                q[key] = json!(n);
            }
            ("research", "web") => q[key] = checked()?,
            ("research", "context" | "continue-from" | "follow-up") => q[key] = json!(take()?),
            ("research", "repo") => q["local"]["repo"] = json!(take()?),
            ("research", "experiments") => q["local"]["experiments"] = checked()?,
            ("research", "path") => {
                let path = take()?;
                ensure!(
                    !path.contains(['\n', '\r']),
                    "Use --path once per file or directory"
                );
                if q["local"]["paths"].is_null() {
                    q["local"]["paths"] = json!([]);
                }
                q["local"]["paths"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(path));
            }
            ("review", "depth") => {
                let v = take()?;
                ensure!(
                    matches!(v.as_str(), "quick" | "full"),
                    "Depth must be quick or full"
                );
                q["program"] = json!(v);
            }
            ("review", "no-codex") => bail!(
                "--no-codex never excluded Codex. Choose a Claude-only profile to exclude Codex or use --no-audit and --no-page-check to skip checks."
            ),
            ("review", "focus") => q[key] = json!(take()?),
            ("review", "since-last-review") => q["delta"] = checked()?,
            ("review", "urgency" | "page" | "at-base" | "at-head") => {
                q["review"][key] = json!(take()?)
            }
            ("review", "max-comments") => q["review"][key] = json!(take()?.parse::<u32>()?),
            (
                "review",
                "prepare-draft" | "no-ledger" | "no-page-check" | "no-audit" | "allow-closed",
            ) => q["review"][key] = checked()?,
            ("review", "lenses") => {
                q["review"][key] = json!(take()?.split(',').collect::<Vec<_>>())
            }
            ("feature", "story" | "base" | "review-only") | ("epic", "done" | "codex-effort") => {
                q[key] = json!(take()?)
            }
            ("feature", "grill" | "gated" | "jira")
            | (
                "epic",
                "stack" | "unattended" | "dry-run" | "integrate" | "refresh" | "finish"
                | "jira-updates",
            )
            | ("feature" | "epic", "codex") => q[key] = checked()?,
            ("epic", "only" | "skip") => q[key] = json!(take()?.split(',').collect::<Vec<_>>()),
            ("feature", "max-retries" | "max-fix-rounds") | ("epic", "concurrency") => {
                q[key] = json!(take()?.parse::<u32>()?)
            }
            ("feature", "context" | "acceptance" | "constraints" | "exclusions")
            | ("feature" | "epic", "verify") => {
                if q[key].is_null() {
                    q[key] = json!([])
                }
                q[key].as_array_mut().unwrap().push(json!(take()?));
            }
            _ => bail!("Unsupported {kind} option --{flag}"),
        }
    }
    let joined = args.join(" ");
    match kind {
        "research" => {
            let local = &q["local"];
            ensure!(
                local.is_null() || q["web"] != true,
                "Use --web separately from local files or experiments"
            );
            ensure!(
                local["repo"].is_string() == local["paths"].is_array(),
                "Use --repo with one or more --path options"
            );
            ensure!(
                q["follow_up"].is_null() || q["continue_from"].is_string(),
                "Use --follow-up with --continue-from"
            );
            if q["deadline"].is_number() {
                ensure!(
                    q["mode"].is_null() || q["mode"] == "by",
                    "Use --deadline only with --mode by"
                );
                q["mode"] = json!("by");
            }
            q["objective"] = json!(joined);
        }
        "review" => {
            ensure!(args.len() <= 1, "Put review instructions after --focus");
            let target = if let Some(repo) = q["repo"].as_str() {
                ensure!(
                    repo.split_once('/')
                        .is_some_and(|(owner, name)| !owner.is_empty()
                            && !name.is_empty()
                            && !name.contains('/'))
                        && !repo.contains('#'),
                    "Supply --repo owner/repo"
                );
                let number = match joined.split_once('#') {
                    Some((scope, number)) => {
                        ensure!(
                            scope.is_empty() || scope.eq_ignore_ascii_case(repo),
                            "The review target conflicts with --repo"
                        );
                        number
                    }
                    None => joined.as_str(),
                };
                ensure!(
                    number.bytes().all(|b| b.is_ascii_digit()),
                    "Enter one pull request number"
                );
                format!("{repo}#{number}")
            } else {
                joined
            };
            q["target"] = json!(target);
        }
        "feature" => {
            if let Some(id) = q["review_only"].as_str() {
                ensure!(
                    id.starts_with("feature-") && id.len() > 8,
                    "Use the Feature run ID from Trails history"
                );
                ensure!(
                    [
                        "base",
                        "story",
                        "verify",
                        "context",
                        "grill",
                        "gated",
                        "jira",
                        "codex",
                        "profile",
                        "max_retries",
                        "max_fix_rounds",
                        "exclusions",
                        "acceptance"
                    ]
                    .iter()
                    .all(|key| q[*key].is_null()),
                    "Review-only reuses the original brief, routes and checks. Supply only reviewer instructions."
                );
            }
            q["goal"] = json!(joined)
        }
        _ => {
            ensure!(args.len() <= 1, "Enter one epic key");
            ensure!(
                ["integrate", "refresh", "finish", "done", "dry_run"]
                    .iter()
                    .filter(|k| !q[**k].is_null())
                    .count()
                    <= 1,
                "Choose one epic operation"
            );
            if ["integrate", "refresh", "finish", "done"]
                .iter()
                .any(|key| !q[*key].is_null())
            {
                ensure!(
                    !joined.is_empty(),
                    "Supply the epic key before the operation"
                );
                ensure!(
                    q.as_object().unwrap().keys().all(|k| matches!(
                        k.as_str(),
                        "kind" | "repo" | "integrate" | "refresh" | "finish" | "done"
                    )),
                    "An active epic uses its approved settings. Only --repo can accompany an operation."
                );
                if let Some(story) = q["done"].as_str() {
                    q["done"] = json!(story.to_ascii_uppercase());
                }
            } else if q["repo"].is_null() {
                q["repo"] = json!(cwd);
            }
            q["epic"] = json!(joined.to_ascii_uppercase());
        }
    }
    Ok(q)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn research_opens_a_draft_without_the_local_checkout() {
        let q = parse("/trail-research Compare alternatives --mode for --seconds 1200 --lead resumed --web --context 'Prior evidence' --continue-from run-a --profile Work", "/private").unwrap();
        assert_eq!(
            q,
            json!({"kind":"research","objective":"Compare alternatives","mode":"for","seconds":1200,"lead":"resumed","web":true,"context":"Prior evidence","continue_from":"run-a","profile":"Work"})
        );
        assert_eq!(
            parse("/trails research --deadline 2000000000", "").unwrap()["mode"],
            "by"
        );
        for flag in [
            "--mode on",
            "--lead one",
            "--seconds 0",
            "--deadline 20 --mode for",
            "--web=no",
            "--repo private",
            "--web --experiments",
            "--path README.md",
            "--follow-up 'Which option?'",
        ] {
            assert!(parse(&format!("/trail-research Test {flag}"), "").is_err());
        }
    }
    #[test]
    fn local_research_is_explicit_and_preserves_individual_paths() {
        let q = parse("/trail-research Compare --repo /approved --path 'a b' --path src --experiments --continue-from prior --follow-up 'What changed?'", "/ignored").unwrap();
        assert_eq!(
            q["local"],
            json!({"repo":"/approved", "paths":["a b","src"], "experiments":true})
        );
        assert_eq!(q["follow_up"], "What changed?");
        assert_eq!(
            parse("/trail-research Check --experiments", "/ignored").unwrap()["local"],
            json!({"experiments":true})
        );
    }
    #[test]
    fn workspace_and_catalog_have_distinct_local_commands() {
        assert_eq!(parse(" /trails  ", "").unwrap(), json!({"workspace":true}));
        assert_eq!(parse("/trails help", "").unwrap(), json!({"help":true}));
        assert_eq!(parse("/collie-workflows", "").unwrap(), json!({}));
        for retired in [
            "/flock",
            "/flock review",
            "/flock-review",
            "/flock-feature",
            "/flock-epic",
        ] {
            assert_eq!(command(retired), None);
            assert!(parse(retired, "").is_err());
        }
    }
    #[test]
    fn native_requests_keep_the_scope_and_quoted_flags() {
        let q=parse("/trail-review 42 --repo acme/web --focus \"what's missing?\" --depth quick --since-last-review","").unwrap();
        assert_eq!(q["target"], "acme/web#42");
        assert_eq!(q["focus"], "what's missing?");
        assert_eq!(q["delta"], true);
        let q=parse("/trail-feature Don't drop filters --verify 'cargo test' --verify 'cargo fmt --check' --gated","/work").unwrap();
        assert_eq!(q["goal"], "Don't drop filters");
        assert_eq!(q["verify"], json!(["cargo test", "cargo fmt --check"]));
        assert_eq!(q["repo"], "/work");
        let q = parse("/trails epic DEV-5 --only DEV-1,DEV-2 --dry-run", "/work").unwrap();
        assert_eq!(q["only"], json!(["DEV-1", "DEV-2"]));
        assert_eq!(q["dry_run"], true);
    }
    #[test]
    fn review_repository_is_never_shadowed_by_the_task_checkout() {
        for number in ["#42", "42", "acme/web#42"] {
            let q = parse(&format!("/trail-review {number} --repo acme/web"), "/other").unwrap();
            assert_eq!(q["target"], "acme/web#42");
        }
        assert_eq!(
            parse("/trail-review --repo acme/web", "/other").unwrap()["target"],
            "acme/web#"
        );
        assert!(parse("/trail-review other/org#42 --repo acme/web", "/other").is_err());
    }
    #[test]
    fn quoted_inline_flags_keep_their_whole_value() {
        let q=parse(r#"/trail-feature Don't drop filters --verify="cargo test --locked" --verify='cargo fmt --check'"#,"").unwrap();
        assert_eq!(
            q["verify"],
            json!(["cargo test --locked", "cargo fmt --check"])
        );
        assert_eq!(q["goal"], "Don't drop filters");
        assert_eq!(
            parse(r#"/trail-review 42 --focus="cache invalidation""#, "").unwrap()["focus"],
            "cache invalidation"
        );
        assert!(parse(r#"/trail-feature Fix --verify="cargo test"#, "").is_err());
    }
    #[test]
    fn reopen_epic_only_requires_a_checkout_when_explicit() {
        let q = parse("/trail-epic ac-1 --done ac-2", "/other").unwrap();
        assert!(q["repo"].is_null());
        assert_eq!(q["done"], "AC-2");
        let q = parse("/trail-epic AC-1 --finish --repo /repo", "/other").unwrap();
        assert_eq!(q["repo"], "/repo");
        assert!(parse("/trail-epic AC-1 --finish --unattended", "/other").is_err());
        assert_eq!(
            parse("/trail-epic AC-1 --dry-run", "/repo").unwrap()["repo"],
            "/repo"
        );
    }
    #[test]
    fn invalid_drafts_are_never_reinterpreted() {
        for text in [
            "/trail-epic DEV-1 --integrate --dry-run",
            "/trail-feature --story",
            "/trail-review 1 --typo",
            "/trail-review 1 --no-codex",
            "/trail-feature 'broken",
            "/trail-epic DEV-8 --stack=false",
        ] {
            assert!(parse(text, "/repo").is_err(), "{text}");
        }
        for text in [
            "/review-flow 42",
            "/feature-flow thing",
            "/epic-flow D-1",
            "please use /trails",
            "/trail-extra",
        ] {
            assert_eq!(command(text), None)
        }
    }
}
