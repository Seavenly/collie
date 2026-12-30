//! Delivery has an independent preview and approval. Everything shown to
//! the owner is bound to a branch tip, candidate heads and local reviews.
use super::*;
use git::{ancestor, git, sha};
use std::collections::BTreeSet;

fn reviews() -> Result<Vec<V>> {
    service(crate::review::registry::list(true, false))
}
fn local<'a>(entries: &'a [V], s: &V) -> Option<&'a V> {
    entries.iter().find(|row| {
        row["kind"] == "legacy"
            && row["worktree"] == s["worktree"]
            && row["base"] == s["stackBase"]
            && row["branch"] == s["branch"]
    })
}

fn approved(entries: &[V], story: &V) -> Result<bool> {
    let Some(row) = local(entries, story) else {
        return Ok(false);
    };
    if row["lifecycle"] != "approved" {
        return Ok(false);
    }
    ensure!(
        row["health"].is_null() || row["health"] == "current",
        "Approved worktree is no longer current"
    );
    Ok(true)
}

fn head(repo: &Path, s: &V) -> Result<String> {
    let wt = Path::new(text(s, "worktree")?);
    let branch = text(s, "branch")?;
    git::validate_branch(repo, branch)?;
    let name = format!("refs/heads/{branch}");
    ensure!(
        git(wt, &["symbolic-ref", "HEAD"])? == name
            && git(wt, &["status", "--porcelain"])?.is_empty(),
        "Inspect uncommitted work or branch changes in {}",
        wt.display()
    );
    let head = sha(repo, &name)?;
    ensure!(
        sha(wt, "HEAD")? == head,
        "Worktree head and branch disagree"
    );
    Ok(head)
}

fn cleanup_head(repo: &Path, row: &V) -> Result<String> {
    let head = head(repo, row)?;
    let path = Path::new(text(row, "worktree")?);
    ensure!(
        git(
            path,
            &[
                "status",
                "--porcelain",
                "--ignored",
                "--untracked-files=normal"
            ]
        )?
        .is_empty(),
        "Move ignored and untracked files out of {} before removing this worktree",
        path.display()
    );
    Ok(head)
}

fn merged(run: &V, row: &V) -> Result<Option<V>> {
    let branch = text(row, "branch")?;
    let target = text(run, "target")?;
    let pulls = git::github(
        run,
        &[
            "pr",
            "list",
            "--state",
            "merged",
            "--head",
            branch,
            "--base",
            target,
            "--json",
            "number,state,headRefName,baseRefName,headRefOid,isCrossRepository,mergedAt",
        ],
    )?;
    let repo = Path::new(text(run, "repo")?);
    let old = text(row, "reviewedHead")?;
    let matching = pulls
        .as_array()
        .context("Invalid GitHub results")?
        .iter()
        .find(|v| {
            v["state"] == "MERGED"
                && v["isCrossRepository"] == false
                && v["headRefName"] == branch
                && v["baseRefName"] == target
                && v["headRefOid"]
                    .as_str()
                    .is_some_and(|h| h == old || ancestor(repo, old, h))
        });
    Ok(matching.cloned())
}

fn landed(run: &mut V, key: &str, approved_head: &str) {
    let s = &mut run["stories"][key];
    s["landed"] = true.into();
    s["approvedHead"] = approved_head.into();
    if s["label"] == "human-gate" {
        s["state"] = "integrated".into();
        s["needsHuman"] = "Confirm the human gate after landing".into();
    } else {
        s["state"] = "done".into();
        s["needsHuman"] = V::Null;
        tracker::transition(run, key, "Done");
    }
}

// Use merged PR evidence on main. A squash merge need not contain any
// individual feature commit. Never infer human completion from a merge.
pub(super) fn reconcile(run: &mut V) -> Result<()> {
    git::observe(run, true)?;
    let entries = reviews().ok();
    let repo = PathBuf::from(text(run, "repo")?);
    for key in names(&run["stories"]) {
        let s = &run["stories"][&key];
        if s["state"] != "built" || s["reviewedHead"].is_null() {
            continue;
        }
        if run["branch"] == run["target"] && run["identity"]["origin"].is_string() {
            match merged(run, s) {
                Ok(Some(pr)) => {
                    let head = text(&pr, "headRefOid")?.to_owned();
                    run["stories"][&key]["pr"] = pr;
                    landed(run, &key, &head);
                    continue;
                }
                Ok(None) => {}
                Err(e) => {
                    run["githubWarning"] = format!("Could not confirm merges: {e}").into();
                }
            }
        } else if let Some(head) = s["approvedHead"].as_str().map(str::to_owned)
            && run["tip"]
                .as_str()
                .is_some_and(|t| ancestor(&repo, &head, t))
        {
            landed(run, &key, &head);
            continue;
        }
        if let Some(entries) = entries.as_ref() {
            let row = &mut run["stories"][&key];
            let entry = local(entries, row);
            row["localReviewId"] = json!(entry.and_then(crate::review::registry::local_slug));
            if entry.is_some_and(|r| {
                r["lifecycle"] == "changes_requested" || r["status"] == "changes_requested"
            }) || (row["ownerApproved"] == true && !approved(entries, row)?)
            {
                row["agentApproved"] = false.into();
                row["state"] = "needs-human".into();
                row["needsHuman"] = "Review changed. Recheck the feature.".into();
            }
            row["ownerApproved"] = approved(entries, row)?.into();
        }
    }
    children::invalidate(run);
    Ok(())
}

fn files(repo: &Path, from: &str, to: &str) -> Result<BTreeSet<String>> {
    Ok(git(repo, &["diff", "--name-only", "-z", from, to, "--"])?
        .split_terminator('\0')
        .map(str::to_string)
        .collect())
}

fn entry(run: &V, repo: &Path, key: &str, story: &V) -> Result<V> {
    let head = head(repo, story)?;
    let reviewed = text(story, "reviewedHead")?;
    let base = text(story, "stackBase")?;
    ensure!(
        ancestor(repo, base, reviewed) && ancestor(repo, reviewed, &head),
        "Review {key} again. Branch history changed."
    );
    let changes = git(
        repo,
        &["log", "--format=%H %s", &format!("{reviewed}..{head}")],
    )?;
    let stat = git(repo, &["diff", "--stat", base, &head, "--"])?;
    let mut obligations = vec![];
    for issue in [
        "uncoveredAcceptance",
        "deferredProof",
        "openFindings",
        "stuck",
    ] {
        if story["outcome"][issue]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            obligations.push(issue);
        }
    }
    if !changes.is_empty() {
        obligations.push("reviewFixes")
    }
    if story["audit"]["unverified"]
        .as_array()
        .is_some_and(|a| !a.is_empty())
    {
        obligations.push("unverified")
    }
    let mut adjusted = json!({});
    for dependency in names(&story["stackedOn"]) {
        let blocker = &run["stories"][&dependency];
        let accepted = blocker["approvedHead"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| self::head(repo, blocker).ok());
        if story["stackedOn"][&dependency] != json!(accepted) {
            adjusted[dependency] = json!(accepted)
        }
    }
    Ok(
        json!({"story":key,"branch":story["branch"],"worktree":story["worktree"],"head":head,
        "reviewedHead":reviewed,"reviewSlug":story["reviewSlug"],"base":base,"stat":stat,
        "reviewFixes":changes,"audit":story["audit"],"outcome":story["outcome"],"obligations":obligations,
        "stackedOn":story["stackedOn"],"changedBlockers":adjusted,"humanAction":story["humanAction"]}),
    )
}

pub(super) fn preview(run: &V, q: &V) -> Result<V> {
    let action = text(q, "action")?;
    let mut fresh = run.clone();
    git::observe(&mut fresh, false)?;
    let repo = Path::new(text(run, "repo")?);
    let named = run["target"] != run["branch"];
    let mut plan = json!({"id":run["id"],"epic":run["epic"],"profile":run["profile"],"repo":run["repo"],
        "revision":run["revision"],"branch":run["branch"],"target":run["target"],"tip":fresh["tip"],
        "targetTip":fresh["targetTip"],"execution":run["execution"],"gate":run["gate"],
        "state":"preview","stage":"delivery","items":[]});
    if action == "epic_cleanup" {
        let mut rows = vec![];
        for key in names(&run["stories"]) {
            if q["keys"].is_array() && !strings(&q["keys"]).any(|s| s == key) {
                continue;
            }
            let s = &run["stories"][&key];
            if s["landed"] == true && s["cleaned"] != true && s["worktree"].is_string() {
                let current = cleanup_head(repo, s)?;
                ensure!(
                    s["approvedHead"] == current
                        || ancestor(repo, &current, text(s, "approvedHead")?),
                    "Unlanded edits remain in {key}"
                );
                rows.push(json!({"story":key,"worktree":s["worktree"],"branch":s["branch"],"head":current,"base":s["stackBase"]}));
            }
        }
        ensure!(!rows.is_empty(), "No clean landed worktrees selected");
        plan["items"] = json!(rows);
        plan["kind"] = "cleanup".into();
        plan["summary"] =
            "Remove these landed local reviews and clean worktrees. Keep branches.".into();
        return Ok(plan);
    }
    ensure!(
        run["unattended"] != true,
        "Return to attended operation before delivery"
    );
    ensure!(
        run["identity"]["origin"].is_string(),
        "Set up a single origin for delivery."
    );
    if action == "epic_pr" {
        ensure!(
            !named,
            "Story PR delivery applies to the target branch only"
        );
        let key = text(q, "story")?;
        let story = &run["stories"][key];
        ensure!(
            story["state"] == "built" && approved(&reviews()?, story)?,
            "Select a locally approved story"
        );
        ensure!(
            names(&story["stackedOn"])
                .iter()
                .all(|dep| run["stories"][dep]["state"] == "done"),
            "Land the stacked blockers first"
        );
        let branch = text(story, "branch")?;
        plan["remoteHead"] = json!(git::remote(repo, branch)?);
        plan["items"] = json!([entry(run, repo, key, story)?]);
        plan["kind"] = "draft-pr".into();
        plan["summary"] =
            format!("Verify and push {branch}, then open a draft PR for {key}.").into();
        return Ok(plan);
    }
    ensure!(named, "Stories on main land through individual PRs");
    if fresh["tip"].is_null() {
        ensure!(
            action == "epic_integrate",
            "Create the named integration branch before refreshing"
        );
        plan["kind"] = "create".into();
        plan["summary"] = "Create the integration branch at the target tip on origin.".into();
        return Ok(plan);
    }
    let tip = text(&fresh, "tip")?;
    if action == "epic_refresh" {
        if run["refresh"].is_object() {
            ensure!(
                run["refresh"]["stackBase"] != tip,
                "An earlier refresh is still waiting for review"
            );
            plan["supersededRefresh"] = run["refresh"].clone();
        }
        let target = text(&fresh, "targetTip")?;
        ensure!(
            !ancestor(repo, target, tip),
            "Integration branch is current"
        );
        let base = git(repo, &["merge-base", target, tip])
            .context("Refresh local refs before comparing branches")?;
        let paths = files(repo, &base, target)?;
        let changed = files(repo, &base, tip)?;
        plan["bothSides"] = json!(paths.intersection(&changed).collect::<Vec<_>>());
        plan["kind"] = "refresh".into();
        plan["summary"] = if plan["supersededRefresh"].is_object() {
            "Replace the stale refresh with a new review. Keep the previous review and worktree. No push."
        } else {
            "Merge the target into a local candidate, verify it and register a review. No push."
        }.into();
        return Ok(plan);
    }
    let entries = reviews()?;
    if run["refresh"].is_object() && approved(&entries, &run["refresh"])? {
        ensure!(
            run["refresh"]["stackBase"] == tip,
            "Remote tip moved. Review a fresh merge candidate."
        );
        plan["kind"] = "land-refresh".into();
        plan["items"] = json!([entry(run, repo, "refresh", &run["refresh"])?]);
        plan["summary"] = "Recheck and land the approved refresh on the integration branch.".into();
        return Ok(plan);
    }
    let mut rows = vec![];
    let mut included = BTreeSet::new();
    for key in run["waves"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(strings)
    {
        let s = &run["stories"][key];
        if q["keys"].is_array() && !strings(&q["keys"]).any(|s| s == key) {
            continue;
        }
        if s["state"] != "built" || !approved(&entries, s)? {
            continue;
        }
        if !strings(&s["blockedBy"]).all(|dep| {
            run["stories"][dep]["state"] == "done"
                || included.contains(dep)
                || (run["stories"].get(dep).is_none() && run["outside"][dep]["category"] == "done")
        }) {
            continue;
        }
        rows.push(entry(run, repo, key, s)?);
        included.insert(key.to_owned());
    }
    ensure!(
        !rows.is_empty(),
        "No approved, dependency-ready local reviews"
    );
    plan["kind"] = "integrate".into();
    plan["items"] = json!(rows);
    plan["summary"] = format!(
        "Verify and fast-forward {} approved stories in order.",
        rows.len()
    )
    .into();
    Ok(plan)
}

pub(super) fn confirm(root: &Path, run: &mut V, mut plan: V, q: &V) -> Result<()> {
    ensure!(
        run["delivery"].is_null(),
        "Resume the outstanding delivery first"
    );
    let mut fresh = run.clone();
    git::observe(&mut fresh, false)?;
    ensure!(
        fresh["tip"] == plan["tip"] && fresh["targetTip"] == plan["targetTip"],
        "Branch moved since preview. Inspect a fresh delivery plan."
    );
    let mut items = vec![];
    let mut accepted = BTreeSet::new();
    for row in plan["items"].as_array().into_iter().flatten() {
        let key = text(row, "story")?;
        if plan["kind"] == "integrate" {
            if q["keys"].is_array() && !strings(&q["keys"]).any(|s| s == key) {
                continue;
            }
            let pending = &run["stories"][key];
            for dep in strings(&pending["blockedBy"]) {
                ensure!(
                    run["stories"][dep]["state"] == "done"
                        || accepted.contains(dep)
                        || (run["stories"].get(dep).is_none()
                            && run["outside"][dep]["category"] == "done"),
                    "Approve blocker {dep} first"
                );
            }
            accepted.insert(key.to_owned());
        }
        if matches!(plan["kind"].as_str(), Some("integrate" | "draft-pr")) {
            children::current(root, &run["stories"][key])?;
        }
        for obligation in strings(&row["obligations"]) {
            let disposition = &q["dispositions"][key][obligation];
            ensure!(
                disposition == "follow-up" || disposition == "waived",
                "Resolve {key} {obligation} as follow-up or waived, or omit this story."
            );
        }
        items.push(row.clone());
    }
    ensure!(
        !items.is_empty() || plan["items"] == json!([]),
        "No stories selected"
    );
    plan["items"] = json!(items);
    plan["dispositions"] = q["dispositions"].clone();
    plan["next"] = 0.into();
    plan["expected"] = plan["tip"].clone();
    plan["attempted"] = false.into();
    plan["token"] = uuid::Uuid::new_v4().to_string().into();
    store::decision(
        run,
        json!({"delivery":plan["kind"],"items":items,"dispositions":plan["dispositions"],
            "supersededRefresh":plan["supersededRefresh"]}),
    );
    run["deliveryError"] = V::Null;
    run["delivery"] = plan;
    run["stage"] = "delivery".into();
    Ok(())
}

fn candidate(root: &Path, run: &mut V, tip: &str, other: &str, title: &str) -> Result<String> {
    let repo = PathBuf::from(text(run, "repo")?);
    let revision = match git::merge(&repo, tip, other, title)? {
        git::Merge::Clean(id) => id,
        git::Merge::Conflict(files) => {
            // Reproduce the unmerged index away from the approved worktree.
            // Persist the path first. Recovery never resets a human's repair.
            let token = uuid::Uuid::parse_str(text(&run["delivery"], "token")?)?;
            let path = store::dir(root, text(run, "id")?)?.join(format!("repair-{token}"));
            let wt = path.to_str().context("Invalid repair worktree path")?;
            run["delivery"]["repair"] =
                json!({"worktree":wt,"base":tip,"other":other,"files":files});
            store::save(root, run)?;
            git(&repo, &["worktree", "add", "--detach", wt, tip])?;
            let result = git(
                &path,
                &[
                    "-c",
                    "rerere.enabled=false",
                    "merge",
                    "--no-commit",
                    "--no-ff",
                    "--no-edit",
                    other,
                ],
            );
            if git(&path, &["ls-files", "--unmerged"])?.is_empty() {
                result.with_context(|| format!("Could not reproduce merge conflict in {wt}"))?;
            }
            bail!(
                "Merge conflict in {files}. Inspect the detached repair worktree at {wt}. Review any fixes before retrying delivery."
            )
        }
    };
    let tree = git::Detached::new(root, run, &revision)?;
    feature::candidate_gate(root, run, &tree.path)?;
    ensure!(
        sha(&tree.path, "HEAD")? == revision,
        "Candidate head changed during verification"
    );
    Ok(revision)
}

// Only fast-forward the exact approved ref. A plain push could recreate
// a branch deleted between ls-remote and the push advertisement.
fn push(
    root: &Path,
    run: &mut V,
    branch: &str,
    expected: Option<&str>,
    revision: &str,
) -> Result<()> {
    scheduler::active(root, run)?;
    git::check_repo(run)?;
    let path = PathBuf::from(text(run, "repo")?);
    let repo = path.as_path();
    ensure!(crate::git::revision(revision), "Invalid candidate");
    git::validate_branch(repo, branch)?;
    let actual = git::remote(repo, branch)?;
    if actual.as_deref() == Some(revision) {
        return Ok(());
    }
    ensure!(
        actual.as_deref() == expected,
        "Target moved. Recheck the branch before delivery."
    );
    if let Some(tip) = expected {
        ensure!(
            ancestor(repo, tip, revision),
            "Candidate is not a fast-forward"
        )
    }
    run["delivery"]["attempted"] = true.into();
    store::save(root, run)?;
    git(
        repo,
        &[
            "push",
            &format!(
                "--force-with-lease=refs/heads/{branch}:{}",
                expected.unwrap_or("")
            ),
            "--porcelain",
            "--no-follow-tags",
            "origin",
            &format!("{revision}:refs/heads/{branch}"),
        ],
    )?;
    ensure!(
        git::remote(repo, branch)?.as_deref() == Some(revision),
        "Could not confirm remote update"
    );
    Ok(())
}

fn registry(repo: &Path, args: &[&str]) -> Result<()> {
    service(crate::provider::read(
        "tuicr-reviews",
        args,
        Some(repo),
        32768,
        20,
        false,
    ))?;
    Ok(())
}

fn refresh(root: &Path, run: &mut V, plan: &V) -> Result<()> {
    let repo = PathBuf::from(text(run, "repo")?);
    let tip = text(plan, "tip")?;
    let target = text(plan, "targetTip")?;
    ensure!(
        git::remote(&repo, text(run, "branch")?)?.as_deref() == Some(tip)
            && git::remote(&repo, text(run, "target")?)?.as_deref() == Some(target),
        "Refresh inputs changed"
    );
    let token = &text(plan, "token")?[..12];
    let branch = format!("agt/refresh-{token}");
    let slug = format!("flock-refresh-{token}");
    let folder = store::dir(root, text(run, "id")?)?.join(&slug);
    let wt = folder.to_str().context("Invalid refresh path")?;
    let revision = if let Some(id) = plan["verified"].as_str() {
        id.to_owned()
    } else {
        let title = format!("{}: Refresh integration branch", text(run, "epic")?);
        let id = candidate(root, run, tip, target, &title)?;
        run["delivery"]["verified"] = id.clone().into();
        store::save(root, run)?;
        id
    };
    if !folder.exists() {
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--no-track",
                "-b",
                &branch,
                wt,
                &revision,
            ],
        )?;
    }
    let mut story = json!({"branch":branch,"worktree":wt,"stackBase":tip,"reviewedHead":revision,
        "reviewSlug":slug,"bothSides":plan["bothSides"]});
    ensure!(head(&repo, &story)? == revision, "Refresh worktree changed");
    if local(&reviews()?, &story).is_none() {
        let summary = format!(
            "Refresh {} · {} files touched on both sides",
            text(run, "branch")?,
            strings(&plan["bothSides"]).count()
        );
        registry(
            &repo,
            &[
                "add",
                "--repo",
                text(run, "repo")?,
                "--worktree",
                wt,
                "--branch",
                &branch,
                "--base",
                tip,
                "--slug",
                &slug,
                "--summary",
                &summary,
            ],
        )?;
    }
    let entries = reviews()?;
    let entry = local(&entries, &story).context("Refresh review was not retained")?;
    story["localReviewId"] = json!(crate::review::registry::local_slug(entry));
    run["refresh"] = story;
    run["summary"] = "Refresh verified. Inspect it in local Review before integrating.".into();
    Ok(())
}

fn cleanup(root: &Path, run: &mut V, item: &V) -> Result<()> {
    let repo = PathBuf::from(text(run, "repo")?);
    let wt = text(item, "worktree")?;
    let path = Path::new(wt);
    let key = text(item, "story")?;
    let story = &run["stories"][key];
    let child = feature::handle(
        root,
        &json!({"action":"feature_inspect","id":story["child"]}),
    )?;
    ensure!(
        child["parent"] == run["id"]
            && child["worktree"] == wt
            && child["reviewedHead"] == story["reviewedHead"],
        "Linked feature changed"
    );
    if path.exists() {
        ensure!(
            cleanup_head(&repo, item)? == item["head"],
            "Local feature changed"
        );
        let entries = reviews()?;
        ensure!(
            !entries
                .iter()
                .any(|v| v["worktree"] == wt && v["kind"] != "legacy"),
            "Another review owns this checkout"
        );
        if local(&entries, story).is_some() {
            registry(
                &repo,
                &[
                    "rm",
                    "--worktree",
                    wt,
                    "--base",
                    text(item, "base")?,
                    "--branch",
                    text(item, "branch")?,
                ],
            )?;
            ensure!(
                local(&reviews()?, story).is_none(),
                "Local review still registered"
            );
        }
        ensure!(
            cleanup_head(&repo, item)? == item["head"],
            "Local feature changed during cleanup"
        );
        git(&repo, &["worktree", "remove", wt])?;
    }
    run["stories"][key]["cleaned"] = true.into();
    run["stories"][key]["localReviewId"] = V::Null;
    Ok(())
}

fn existing_pr(run: &V, branch: &str) -> Result<Option<V>> {
    let rows = git::github(
        run,
        &[
            "pr",
            "list",
            "--state",
            "all",
            "--head",
            branch,
            "--base",
            text(run, "target")?,
            "--json",
            "number,state,headRefName,baseRefName,headRefOid,isCrossRepository,isDraft,url",
        ],
    )?;
    Ok(rows
        .as_array()
        .context("Missing pull requests")?
        .iter()
        .find(|p| {
            p["isCrossRepository"] == false
                && p["headRefName"] == branch
                && p["baseRefName"] == run["target"]
        })
        .cloned())
}

fn draft_pr(root: &Path, run: &mut V, plan: &V, item: &V, revision: &str) -> Result<()> {
    let key = text(item, "story")?;
    let branch = text(item, "branch")?;
    let target = text(plan, "target")?;
    let repo = Path::new(text(plan, "repo")?);
    ensure!(
        git::remote(repo, target)?.as_deref() == plan["targetTip"].as_str(),
        "Target moved. Refresh the PR plan."
    );
    let pr = if let Some(pr) = existing_pr(run, branch)? {
        ensure!(
            pr["headRefOid"] == revision,
            "An existing PR has a different head"
        );
        pr
    } else {
        push(root, run, branch, plan["remoteHead"].as_str(), revision)?;
        scheduler::active(root, run)?;
        run["delivery"]["attempted"] = true.into();
        store::save(root, run)?;
        let title = format!("{key}: Feature implementation");
        service(crate::provider::read(
            "gh",
            &[
                "pr",
                "create",
                "--draft",
                "--base",
                target,
                "--head",
                branch,
                "--title",
                &title,
                "--body",
                &format!("Implementation for {key}. Local checks passed."),
            ],
            Some(repo),
            65536,
            60,
            false,
        ))?;
        existing_pr(run, branch)?.context("Could not verify the new PR")?
    };
    ensure!(pr["headRefOid"] == revision, "GitHub PR head changed");
    run["stories"][key]["pr"] = pr;
    Ok(())
}

fn item_delivery(root: &Path, run: &mut V, plan: &V, item: &V) -> Result<()> {
    let kind = text(plan, "kind")?;
    if kind == "cleanup" {
        return cleanup(root, run, item);
    }
    let repo = PathBuf::from(text(run, "repo")?);
    let key = text(item, "story")?;
    let story = if kind == "land-refresh" {
        &run["refresh"]
    } else {
        &run["stories"][key]
    };
    ensure!(
        approved(&reviews()?, story)? && head(&repo, item)? == item["head"],
        "Local approval or head changed for {key}"
    );
    let tip = text(plan, "expected")?;
    let selected = text(item, "head")?;
    let revision = if let Some(id) = plan["verified"].as_str() {
        id.to_owned()
    } else {
        ensure!(
            git::remote(&repo, text(run, "branch")?)?.as_deref() == Some(tip),
            "Target moved. Preview delivery again."
        );
        let id = match kind {
            "draft-pr" => candidate(
                root,
                run,
                selected,
                tip,
                &format!("{key}: Reconcile landed blockers"),
            )?,
            "land-refresh" => {
                ensure!(
                    ancestor(&repo, tip, selected),
                    "Refresh is no longer based on the selected tip"
                );
                let tree = git::Detached::new(root, run, selected)?;
                feature::candidate_gate(root, run, &tree.path)?;
                selected.to_owned()
            }
            "integrate" => {
                for dep in names(&item["stackedOn"]) {
                    ensure!(
                        run["stories"][&dep]["landed"] == true
                            || run["stories"][&dep]["state"] == "done",
                        "Land blocker {dep} first"
                    );
                }
                candidate(
                    root,
                    run,
                    tip,
                    selected,
                    &format!("{key}: Integrate approved story"),
                )?
            }
            _ => bail!("Unknown delivery"),
        };
        // Store the verified candidate before the externally observable action.
        run["delivery"]["verified"] = id.clone().into();
        store::save(root, run)?;
        id
    };
    let current = if kind == "land-refresh" {
        &run["refresh"]
    } else {
        &run["stories"][key]
    };
    ensure!(
        approved(&reviews()?, current)? && head(&repo, item)? == selected,
        "Approval changed during verification"
    );
    if kind != "land-refresh" {
        children::current(root, current)?;
    }
    if kind == "draft-pr" {
        return draft_pr(root, run, plan, item, &revision);
    }
    push(root, run, text(plan, "branch")?, Some(tip), &revision)?;
    run["tip"] = revision.clone().into();
    run["delivery"]["expected"] = revision.into();
    if kind == "land-refresh" {
        run["refresh"] = V::Null
    } else {
        landed(run, key, selected)
    }
    Ok(())
}

pub(super) fn execute(root: &Path, run: &mut V) -> Result<()> {
    // Name the lock by what survives a restart, so every run on a repository
    // shares it whether or not it has observed the new device number yet.
    let repository = json!({"inode":run["identity"]["inode"],"origin":run["identity"]["origin"]});
    let lock = format!("epic-delivery-{}", &hash(&repository)[..24]);
    let _delivery = store::lease(root, &lock)?;
    check(root, run)?;
    git::observe(run, true)?;
    let plan = run["delivery"].clone();
    let kind = text(&plan, "kind")?;
    if let Some(wt) = plan["repair"]["worktree"].as_str() {
        bail!("Merge conflict. Check the interrupted repair worktree at {wt} before retrying.")
    }
    match kind {
        "create" => {
            let target = text(&plan, "targetTip")?;
            let repo = Path::new(text(run, "repo")?);
            ensure!(
                git::remote(repo, text(run, "target")?)?.as_deref() == Some(target),
                "Target moved"
            );
            push(root, run, text(&plan, "branch")?, None, target)?;
            run["tip"] = target.into();
            run["summary"] = "Integration branch created. Resume to research stories.".into();
        }
        "refresh" => refresh(root, run, &plan)?,
        _ => {
            let rows = plan["items"]
                .as_array()
                .context("Missing delivery choices")?;
            for (index, item) in rows
                .iter()
                .enumerate()
                .skip(plan["next"].as_u64().unwrap_or(0) as usize)
            {
                scheduler::active(root, run)?;
                let step = run["delivery"].clone();
                item_delivery(root, run, &step, item)?;
                let receipt = json!({"kind":kind,"story":item["story"],"head":item["head"],"previous":step["expected"],
                    "candidate":run["delivery"]["verified"],"at":now()});
                run["deliveries"].as_array_mut().unwrap().push(receipt);
                run["delivery"]["next"] = (index + 1).into();
                run["delivery"]["verified"] = V::Null;
                run["delivery"]["attempted"] = false.into();
                store::save(root, run)?;
            }
            run["summary"] = format!(
                "Completed {} {kind} actions. Review the recorded receipts.",
                rows.len()
            )
            .into();
        }
    }
    run["delivery"] = V::Null;
    Ok(())
}

pub(super) fn finish(run: &mut V) -> Result<()> {
    ensure!(
        run["delivery"].is_null(),
        "Resolve the outstanding delivery first"
    );
    let mut rows = vec!["# Epic close-out".to_owned()];
    for key in names(&run["stories"]) {
        let s = &run["stories"][&key];
        let label = if s["state"] == "done" {
            "Done"
        } else {
            "Follow-up"
        };
        rows.push(format!(
            "- {key} · {label} · {} · {} · {}",
            s["worktree"].as_str().unwrap_or("no checkout"),
            s["branch"].as_str().unwrap_or("no branch"),
            s["reviewSlug"].as_str().unwrap_or("no review")
        ));
    }
    if run["branch"] != run["target"] && run["tip"].is_string() {
        let repo = Path::new(text(run, "repo")?);
        let commits = git(
            repo,
            &[
                "log",
                "--first-parent",
                "--format=%H %s",
                &format!("{}..{}", text(run, "targetTip")?, text(run, "tip")?),
            ],
        )?;
        rows.push("\n## Integration commits outside recorded story landings".into());
        for line in commits.lines() {
            if !run["deliveries"].as_array().into_iter().flatten().any(|r| {
                r["kind"] == "integrate"
                    && r["candidate"]
                        .as_str()
                        .is_some_and(|sha| line.starts_with(sha))
            }) {
                rows.push(format!("- {line}"));
            }
        }
    }
    for decision in run["decisions"].as_array().into_iter().flatten() {
        if let Some(wt) = decision["conflict"]["repair"]["worktree"].as_str() {
            rows.push(format!("- Inspect retained conflict worktree: {wt}"));
        }
    }
    rows.push(
        "\nNo worktree or branch removed. The final integration PR stays with the owner.".into(),
    );
    run["report"] = rows.join("\n").into();
    run["summary"] = "Epic closed. Review the follow-ups and cleanup list.".into();
    Ok(())
}

// A verified tree is still local until the first attempted push. A failure
// before that boundary can release the plan, even when the tip changed
// during verification. Keep uncertain outcomes for an explicit decision.
pub(super) fn record_failure(run: &mut V) {
    let plan = run["delivery"].clone();
    if !plan.is_object() {
        return;
    }
    let index = plan["next"].as_u64().unwrap_or_default() as usize;
    run["deliveryError"] = json!({"kind":plan["kind"],"story":plan["items"][index]["story"],
        "tip":plan["expected"],"candidate":plan["verified"],"error":run["error"],"at":now()});
    if plan["repair"].is_object() {
        run["deliveryError"]["repair"] = plan["repair"].clone();
        store::decision(run, json!({"conflict":run["deliveryError"]}));
    }
    if plan["attempted"] == false
        && (matches!(
            plan["kind"].as_str(),
            Some("create" | "integrate" | "draft-pr" | "land-refresh")
        ) || (plan["kind"] == "refresh" && plan["verified"].is_null()))
    {
        run["delivery"] = V::Null;
        run["summary"] = "Stopped before delivery. Resolve the failure and preview again.".into();
    } else {
        run["summary"] = "Check the recorded action. Resume to reconcile it or stop retrying to keep the current changes.".into();
    }
}

pub(super) fn abandon(run: &mut V) -> Result<()> {
    ensure!(
        run["delivery"].is_object()
            && matches!(
                run["state"].as_str(),
                Some("failed" | "interrupted" | "cancelled")
            ),
        "No paused delivery"
    );
    let plan = run["delivery"].take();
    store::decision(run, json!({"abandonedDelivery":plan,"error":run["error"]}));
    run["state"] = "waiting".into();
    run["stage"] = "delivery-stopped".into();
    run["error"] = V::Null;
    run["summary"] = "Stopped retrying. Existing remote changes, local worktrees and receipts retained. Inspect them before resuming.".into();
    Ok(())
}
