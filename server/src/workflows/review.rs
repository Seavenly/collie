use super::*;
use crate::provider;
pub(super) mod contract;
mod draft;
pub(super) use draft::private_text;
mod evidence;
mod options;
mod page;
pub(super) mod regenerate;
mod render;
mod report;
pub(super) mod structure;
pub(super) mod visual;

pub(super) use options::{configure, estimates, roles};
pub(super) use report::{display_html, handle, project, publish, rendered};

// Only legacy stored runs lack a manifest.
pub(super) fn full(run: &V) -> bool {
    run["manifest"]["output"] == "assessment"
        || run["manifest"].is_null() && run["program"] == "full"
}
pub(super) fn quick(run: &V) -> bool {
    run["manifest"]["output"] == "audit" || run["manifest"].is_null() && run["program"] == "quick"
}
pub(super) fn is_review(run: &V) -> bool {
    full(run) || quick(run)
}

/// A native Flock Review, as opposed to an ordinary Quick or Full program.
pub(super) fn native(run: &V) -> bool {
    is_review(run) && run["input"]["review"].is_object()
}

/// Core steps establish the findings: the reviewers, the critic, Full's
/// adversarial verifier and the audit. Every other step explains, checks or
/// aligns them, so its failure is reported without making the review partial.
pub(super) fn core(step: &V) -> bool {
    match step["role"].as_str() {
        Some("reviewer") => !matches!(step["lens"].as_str(), Some("defence" | "placement")),
        Some("critic") => true,
        Some("verifier" | "auditor") => step["lens"].is_null(),
        _ => false,
    }
}

/// Snapshot gaps and failed core steps make a native review incomplete.
/// Worker-reported gaps and optional steps never do.
pub(super) fn partial(run: &V) -> bool {
    run["snapshot"]["gaps"]
        .as_array()
        .is_some_and(|g| !g.is_empty())
        || run["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| core(s) && s["state"] != "complete")
}

/// Derive the stored posture from the same projection as the report.
pub(super) fn posture(run: &V) -> V {
    report::project(run)["posture"].clone()
}

/// Only the two exported files belong to this store. Task reports have
/// their own lifetime, and unrelated files in a run folder are never swept.
pub(super) fn prune(root: &Path, c: &Connection) -> Result<()> {
    let base = root.canonicalize()?.join("flock-reviews");
    if !base.try_exists()? {
        return Ok(());
    }
    ensure!(base.canonicalize()? == base, "Invalid review folder");
    let mut live = c.prepare("SELECT 1 FROM runs WHERE id=?")?;
    for entry in fs::read_dir(&base)? {
        let entry = entry?;
        let id = entry.file_name();
        let Some(id) = id.to_str() else { continue };
        if uuid::Uuid::parse_str(id).is_err()
            || !entry.file_type()?.is_dir()
            || live.exists([id])?
        {
            continue;
        }
        let path = entry.path();
        let folder = fs::File::open(&path)?;
        if rustix::fs::flock(
            &folder,
            rustix::fs::FlockOperation::NonBlockingLockExclusive,
        )
        .is_err()
        {
            continue;
        }
        ensure!(path.canonicalize()? == path, "Invalid review directory");
        for artifact in ["overview.html", "review.md"] {
            let file = path.join(artifact);
            if file.symlink_metadata().is_ok_and(|m| m.is_file()) {
                fs::remove_file(file)?;
            }
        }
        if fs::read_dir(&path)?.next().is_none() {
            fs::remove_dir(path)?;
        }
    }
    Ok(())
}

pub(super) fn coordinate(key: &str) -> Result<(&str, u64)> {
    let (repo, n) = key.split_once('#').context("Expected owner/repo#number")?;
    let (owner, name) = repo.split_once('/').context("Expected owner/repo")?;
    ensure!(
        [owner, name]
            .iter()
            .all(|s| valid(s) && *s != "." && *s != ".."),
        "Invalid repository"
    );
    ensure!(
        !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()),
        "Use the pull request number without leading zeros or signs"
    );
    let n = n.parse::<u64>()?;
    ensure!(n > 0, "Invalid pull request");
    Ok((repo, n))
}
async fn get(url: &str) -> Result<V> {
    Ok(serde_json::from_slice(
        &provider::read(
            "gh",
            &["api", "--hostname", "github.com", url],
            None,
            4 << 20,
            30,
            false,
        )
        .await?,
    )?)
}
pub(super) async fn prepare(run: &V) -> Result<V> {
    if run["input"]["review"].is_object() && is_review(run) {
        return evidence::collect(run).await;
    }
    if run["target"] == "input" {
        return Ok(json!({"input":run["input"],"gaps":[]}));
    }
    if run["fixture"] == true {
        let broken = run["target"] == "fixture";
        return Ok(
            json!({"base":"practice-v1","head":run["target"],"rules":"Never grant anonymous access.","intent":"Refactor access check","patch":if broken{include_str!("../../../workflows/defect.diff")}else if run["target"]=="clean"{include_str!("../../../workflows/clean.diff")}else{include_str!("../../../workflows/repaired.diff")},"gaps":[]}),
        );
    }
    let (repo, n) = coordinate(run["target"].as_str().unwrap())?;
    let path = format!("repos/{repo}/pulls/{n}");
    let pr = get(&path).await?;
    check_repo(&pr, repo)?;
    ensure!(pr["state"] == "open", "Pull request closed");
    let base = sha(&pr["base"]["sha"])?;
    let head = sha(&pr["head"]["sha"])?;
    ensure!(
        run["pin"]["head"] == head && run["pin"]["base"] == base,
        "PR changed after preview. Preview again."
    );
    let mut gaps = vec![];
    let mut prior = get(&format!("{path}/comments?per_page=100"))
        .await
        .unwrap_or(V::Null);
    if !prior.is_array() || prior.as_array().is_some_and(|a| a.len() == 100) {
        gaps.push("Prior comments unavailable or partial")
    }
    if let Some(items) = prior.as_array_mut() {
        for v in items {
            *v = json!({"path":v["path"],"body":v["body"],"line":v["line"]})
        }
    }
    let checks = get(&format!(
        "repos/{repo}/commits/{head}/check-runs?per_page=100"
    ))
    .await
    .unwrap_or(V::Null);
    let ci: Vec<_> = checks["check_runs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| json!([v["name"], v["conclusion"], v["output"]["summary"]]))
        .collect();
    if ci.is_empty()
        || ci.iter().any(|check| !check[1].is_string())
        || checks["total_count"].as_u64() != Some(ci.len() as u64)
    {
        gaps.push("CI incomplete")
    }
    let rules = provider::read(
        "gh",
        &[
            "api",
            "--hostname",
            "github.com",
            "-H",
            "Accept: application/vnd.github.raw+json",
            &format!("repos/{repo}/contents/AGENTS.md?ref={base}"),
        ],
        None,
        32768,
        20,
        false,
    )
    .await
    .ok()
    .and_then(|b| String::from_utf8(b).ok());
    if rules.is_none() {
        gaps.push("Base AGENTS.md unavailable")
    }
    let comparison = sha(&run["pin"]["comparison"])?;
    let full = get(&format!("repos/{repo}/compare/{base}...{head}")).await?;
    let delta = if run["delta"] == true {
        let info = get(&format!("repos/{repo}/compare/{comparison}...{head}")).await?;
        ensure!(
            info["status"] == "ahead",
            "Prior review is no longer an ancestor"
        );
        let files = info["files"]
            .as_array()
            .context("Missing delta comparison")?;
        ensure!(!files.is_empty(), "No changes since your review");
        if files.len() >= 300 || files.iter().any(|f| !f["patch"].is_string()) {
            gaps.push("Delta truncated or includes unreviewable files");
        }
        Some(info)
    } else {
        None
    };
    let files = full["files"].as_array().context("No comparison")?;
    if Some(files.len() as u64) != pr["changed_files"].as_u64() {
        gaps.push("File list truncated")
    }
    let patch = |files: &[V]| -> Vec<V> {
        files
            .iter()
            .map(|v| json!({"path":v["filename"],"patch":v["patch"],"status":v["status"]}))
            .collect()
    };
    if files.iter().any(|f| !f["patch"].is_string()) {
        gaps.push("Binary or omitted patches")
    }
    let mut evidence = json!({"base":base,"head":head,"comparison":comparison,"title":pr["title"],"intent":pr["body"],"prior":prior,"ci":ci,"rules":rules,"patch":patch(files),"delta":delta.and_then(|v|v["files"].as_array().map(|a|patch(a)))});
    let limit = budget::evidence(run);
    evidence["gaps"] = json!(gaps);
    for field in ["prior", "ci"] {
        if evidence.to_string().len() > limit {
            evidence[field] = V::Null;
            gaps.push("Context exceeds evidence budget");
            evidence["gaps"] = json!(gaps);
        }
    }
    check_size(&evidence, limit)?;
    Ok(evidence)
}
fn check_size(evidence: &V, limit: usize) -> Result<()> {
    let bytes = evidence.to_string().len();
    ensure!(
        bytes <= limit,
        "Diff exceeds bounded review size ({bytes} bytes, limit {limit}). No partial verdict."
    );
    Ok(())
}

pub(super) async fn fresh(run: &V, evidence: &V) -> Result<bool> {
    if run["pin"]["replay"] == true {
        return Ok(true);
    }
    if run["fixture"] == true || run["target"] == "input" {
        return Ok(true);
    }
    let (repo, n) = coordinate(run["target"].as_str().unwrap())?;
    let pr = get(&format!("repos/{repo}/pulls/{n}")).await?;
    check_repo(&pr, repo)?;
    Ok(pr["head"]["sha"] == evidence["head"]
        && pr["base"]["sha"] == evidence["base"]
        && pr["state"] == "open")
}

fn check_repo(pr: &V, repo: &str) -> Result<()> {
    ensure!(
        pr["base"]["repo"]["full_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(repo)),
        "Repository changed. Preview using its canonical owner/repo."
    );
    Ok(())
}
fn sha(v: &V) -> Result<String> {
    Ok(v.as_str()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("Invalid commit")?
        .to_owned())
}

pub(super) async fn pin_for(draft: &V) -> Result<V> {
    let target = draft["target"].as_str().context("Expected a PR")?;
    let delta = draft["delta"] == true;
    let options = &draft["input"]["review"];
    if is_review(draft)
        && options.is_object()
        && (options["at_head"].is_string() || options["allow_closed"] == true)
    {
        let (repo, n) = coordinate(target)?;
        let pr = get(&format!("repos/{repo}/pulls/{n}")).await?;
        check_repo(&pr, repo)?;
        if options["at_head"].is_string() {
            let base = sha(&options["at_base"])?;
            let head = sha(&options["at_head"])?;
            return Ok(json!({"base":base,"head":head,"comparison":base,"replay":true}));
        }
        if pr["state"] != "open" {
            ensure!(!delta, "Closed PRs require full comparison");
            let base = sha(&pr["base"]["sha"])?;
            return Ok(
                json!({"base":base,"head":sha(&pr["head"]["sha"])?,"comparison":base,"closed":true}),
            );
        }
    }
    pin(target, delta).await
}

pub(super) async fn pin(target: &str, delta: bool) -> Result<V> {
    let (repo, n) = coordinate(target)?;
    let path = format!("repos/{repo}/pulls/{n}");
    let pr = get(&path).await?;
    check_repo(&pr, repo)?;
    ensure!(pr["state"] == "open", "Pull request closed");
    let head = sha(&pr["head"]["sha"])?;
    let base = sha(&pr["base"]["sha"])?;
    let comparison = if delta {
        let user = get("user").await?;
        ensure!(user["id"].is_number(), "GitHub login unavailable");
        let mut latest = None;
        for page in 1..=20 {
            let entries = get(&format!("{path}/reviews?per_page=100&page={page}")).await?;
            let rows = entries.as_array().context("Review history unavailable")?;
            for r in rows.iter().filter(|r| {
                r["user"]["id"] == user["id"]
                    && (r["state"] == "APPROVED"
                        || r["state"] == "CHANGES_REQUESTED"
                        || r["state"] == "COMMENTED"
                            && !r["body"].as_str().unwrap_or("").trim().is_empty())
            }) {
                if latest.as_ref().is_none_or(|previous: &V| {
                    previous["submitted_at"].as_str() <= r["submitted_at"].as_str()
                }) {
                    latest = Some(r.clone());
                }
            }
            if rows.len() < 100 {
                break;
            }
            ensure!(
                page < 20,
                "Review history incomplete. Choose full scope explicitly."
            );
        }
        let last = latest.context("No qualifying prior review. Choose full scope explicitly.")?;
        let old = sha(&last["commit_id"])?;
        ensure!(old != head, "No changes since your review");
        let info = get(&format!("repos/{repo}/compare/{old}...{head}")).await?;
        ensure!(
            info["status"] == "ahead",
            "Cannot verify prior review ancestry. Choose full scope explicitly."
        );
        old
    } else {
        base.clone()
    };
    Ok(json!({"base":base,"head":head,"comparison":comparison}))
}

/// Extract a small verified window in the new-side file. Ignore headers and
/// removed lines when mapping line numbers. Unmatched locations stay unlinked.
// A location can disappear through a legitimate merge or exclusion. Flag
// that for inspection without presenting an early candidate as a defect.
pub(super) fn unmatched(steps: &V, audit: &V) -> Vec<String> {
    let location = |f: &V| {
        (
            f["path"].as_str().unwrap_or_default().to_owned(),
            f["line"].as_u64().unwrap_or_default(),
        )
    };
    let audited = ["findings", "contested", "missed"]
        .into_iter()
        .flat_map(|k| audit[k].as_array().into_iter().flatten())
        .map(location)
        .collect::<std::collections::BTreeSet<_>>();
    let original = steps
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["role"] == "reviewer" || s["role"] == "critic")
        .flat_map(|s| s["output"]["findings"].as_array().into_iter().flatten())
        .map(location)
        .collect::<std::collections::BTreeSet<_>>();
    original
        .difference(&audited)
        .take(8)
        .map(|(path, line)| format!("{path}:{line}"))
        .collect()
}

pub(super) fn anchor(patches: &V, path: &str, line: u64) -> Option<String> {
    if !valid_path(path) {
        return None;
    }
    let body = if let Some(diff) = patches.as_str() {
        diff.split("diff --git ").find(|f| {
            f.lines()
                .next()
                .is_some_and(|s| s.ends_with(&format!(" b/{path}")))
        })?
    } else {
        patches.as_array()?.iter().find(|f| f["path"] == path)?["patch"].as_str()?
    };
    let mut number = None;
    let mut window = vec![];
    let mut hit = false;
    for row in body.lines() {
        if row.starts_with("@@ ") {
            if hit {
                break;
            }
            window.clear();
            number = row
                .split_whitespace()
                .nth(2)?
                .strip_prefix('+')?
                .split(',')
                .next()?
                .parse::<u64>()
                .ok();
        } else if let Some(n) = number
            && (row.starts_with('+') || row.starts_with(' '))
        {
            if n.abs_diff(line) <= 3 {
                window.push(format!(
                    "{} {:>5} {}",
                    if n == line { ">" } else { " " },
                    n,
                    row.chars().take(240).collect::<String>()
                ))
            }
            hit |= n == line && row.starts_with('+');
            number = n.checked_add(1);
        }
    }
    hit.then(|| window.join("\n"))
}
fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.chars().any(char::is_control)
        && Path::new(path)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_evidence_gaps_and_core_failures_make_a_review_incomplete() {
        let step = |role: &str, lens: V, state: &str| json!({"role":role,"lens":lens,"state":state,"output":{"gaps":["Could not run the tests"]}});
        let run = |steps: Vec<V>, gaps: V| json!({"snapshot":{"gaps":gaps},"steps":steps});
        let reviewed = vec![
            step("reviewer", V::Null, "complete"),
            step("auditor", V::Null, "complete"),
        ];
        // Worker gaps alone never make a review partial.
        assert!(!partial(&run(reviewed.clone(), json!([]))));
        for (role, lens) in [
            ("explainer", json!("walkthrough")),
            ("explainer", json!("ledger")),
            ("explainer", json!("correction")),
            ("verifier", json!("overview")),
            ("verifier", json!("recheck")),
            ("reviewer", json!("defence")),
            ("reviewer", json!("placement")),
            ("auditor", json!("verdict")),
        ] {
            let mut steps = reviewed.clone();
            steps.push(step(role, lens.clone(), "failed"));
            assert!(!partial(&run(steps, json!([]))), "{role} {lens}");
        }
        for (role, lens) in [
            ("reviewer", V::Null),
            ("reviewer", json!("security")),
            ("critic", V::Null),
            ("verifier", V::Null),
            ("auditor", V::Null),
        ] {
            let mut steps = reviewed.clone();
            steps.push(step(role, lens.clone(), "failed"));
            assert!(partial(&run(steps, json!([]))), "{role} {lens}");
        }
        assert!(partial(&run(reviewed, json!(["CI incomplete"]))));
    }

    #[test]
    fn delivery_uses_one_spelling_of_the_pr_number() {
        assert!(coordinate("user/repo#07").is_err());
        assert!(coordinate("user/repo#+7").is_err());
        assert_eq!(coordinate("user/repo#7").unwrap().1, 7);
    }
    #[test]
    fn anchors_require_new_lines_in_the_right_file() {
        let patch =
            json!([{"path":"a.rs","patch":"@@ -4,3 +8,2 @@\n shared\n-old\n-old\n+replacement"}]);
        assert!(anchor(&patch, "a.rs", 9).unwrap().contains("replacement"));
        assert!(anchor(&patch, "a.rs", 8).is_none());
        assert!(anchor(&patch, "b.rs", 9).is_none());
        assert!(anchor(&patch, "../a.rs", 9).is_none());
    }
}
