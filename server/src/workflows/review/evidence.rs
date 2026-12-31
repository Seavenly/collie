//! Rich Review evidence. Checkout files, comments, CI and explanation
//! candidates are supplementary. Never truncate an approved patch in silence.
use super::*;
use std::collections::BTreeSet;
mod checkout;
mod snapshot;

async fn discussion(repo: &str, n: u64) -> Result<V> {
    let (owner, name) = repo.split_once('/').context("Expected owner/repo")?;
    const QUERY: &str = r#"query($owner:String!, $name:String!, $number:Int!) {
      repository(owner:$owner,name:$name) { pullRequest(number:$number) {
        reviewThreads(last:50) { pageInfo { hasPreviousPage } nodes {
          isResolved isOutdated path line comments(last:5) {
            pageInfo { hasPreviousPage } nodes { author { login } body }
          }
        } }
        reviews(last:30) { pageInfo { hasPreviousPage } nodes { author {login} state body } }
        comments(last:30) { pageInfo { hasPreviousPage } nodes { author {login} body } }
        closingIssuesReferences(first:16) { nodes { number title } }
      } }
    }"#;
    let bytes = provider::read(
        "gh",
        &[
            "api",
            "--hostname",
            "github.com",
            "graphql",
            "-f",
            &format!("query={QUERY}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
            "-F",
            &format!("number={n}"),
        ],
        None,
        2 << 20,
        25,
        false,
    )
    .await?;
    let mut v: V = serde_json::from_slice(&bytes)?;
    ensure!(v["errors"].is_null(), "Partial response from GitHub");
    let prior = v["data"]["repository"]["pullRequest"].take();
    for key in ["reviewThreads", "reviews", "comments"] {
        ensure!(
            prior[key]["nodes"].is_array(),
            "Prior discussion unavailable"
        );
    }
    Ok(prior)
}

async fn checks(repo: &str, head: &str) -> (V, V, bool) {
    let data = get(&format!(
        "repos/{repo}/commits/{head}/check-runs?per_page=100"
    ))
    .await
    .unwrap_or_default();
    let runs = data["check_runs"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut partial = runs.is_empty() || data["total_count"] != runs.len() as u64;
    let mut annotations = vec![];
    let mut ci = vec![];
    let mut requests = 0;
    for run in runs {
        partial |= !run["conclusion"].is_string();
        ci.push(json!({"check":run["name"],"conclusion":run["conclusion"],"summary":run["output"]["summary"]}));
        let count = run["output"]["annotations_count"]
            .as_u64()
            .unwrap_or_default();
        if count == 0 {
            continue;
        }
        let Some(id) = run["id"].as_u64().filter(|_| requests < 10) else {
            partial = true;
            continue;
        };
        requests += 1;
        let results = get(&format!(
            "repos/{repo}/check-runs/{id}/annotations?per_page=100"
        ))
        .await
        .unwrap_or_default();
        let rows = results.as_array().map(Vec::as_slice).unwrap_or_default();
        partial |= rows.len() as u64 != count;
        for a in rows {
            annotations.push(json!({"check":run["name"],"path":a["path"],"line":a["start_line"],
                "end_line":a["end_line"],"level":a["annotation_level"],"title":a["title"],
                "message":a["message"].as_str().unwrap_or_default().chars().take(800).collect::<String>()}));
        }
    }
    (V::Array(ci), V::Array(annotations), partial)
}

fn removed(patches: &[V], mut remaining: usize) -> V {
    // Repeated paths can expand a small diff dramatically. Count every
    // candidate but never materialize more than a whole snapshot could fit.
    let mut count = 0usize;
    let mut rows = vec![];
    for file in patches {
        let Some(diff) = file["patch"].as_str() else {
            continue;
        };
        let added: BTreeSet<_> = diff
            .lines()
            .filter_map(|s| s.strip_prefix('+'))
            .map(str::trim)
            .collect();
        let mut old = 0u64;
        for row in diff.lines() {
            if row.starts_with("@@ ") {
                old = row
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.strip_prefix('-'))
                    .and_then(|s| s.split(',').next()?.parse().ok())
                    .unwrap_or(0);
                continue;
            }
            if row.starts_with(' ') {
                old = old.saturating_add(1);
                continue;
            }
            let Some(text) = row.strip_prefix('-').map(str::trim) else {
                continue;
            };
            let line = old;
            old = old.saturating_add(1);
            if text.len() < 4 || added.contains(text) {
                continue;
            }
            let kind = if ["//", "/*", "* ", "# ", "<!--"]
                .iter()
                .any(|s| text.starts_with(s))
            {
                "comment"
            } else if ["assert", "test(", "it(", "expect(", "def test", "fn test"]
                .iter()
                .any(|s| text.contains(s))
            {
                "test"
            } else if [
                "if ",
                "if(",
                "require",
                "guard ",
                "throw ",
                "ensure!",
                "return Err",
                "match ",
                "raise ",
            ]
            .iter()
            .any(|s| text.contains(s))
            {
                "guard"
            } else if ["const ", "static ", "final "]
                .iter()
                .any(|s| text.contains(s))
            {
                "constant"
            } else {
                continue;
            };
            count += 1;
            if remaining == 0 {
                continue;
            }
            let item = json!({"id":format!("r{count}"),"path":file.get("old_path").filter(|v|v.is_string()).unwrap_or(&file["path"]),"old_line":line,"kind":kind,"text":text.chars().take(300).collect::<String>()});
            let bytes = item.to_string().len();
            if bytes <= remaining {
                rows.push(item);
            }
            remaining = remaining.saturating_sub(bytes);
        }
    }

    json!({"total":count,"items":rows})
}

async fn github_diff(
    repo: &str,
    from: &str,
    head: &str,
    delta: bool,
) -> Result<(Vec<V>, Option<String>)> {
    let full = get(&format!("repos/{repo}/compare/{from}...{head}")).await?;
    ensure!(
        !delta || full["status"] == "ahead",
        "Prior review is no longer an ancestor"
    );
    let files = full["files"].as_array().context("Missing comparison")?;
    ensure!(!files.is_empty(), "No changed files in this comparison");
    Ok((
        files
            .iter()
            .map(|file| {
                json!({"path":file["filename"],"old_path":file["previous_filename"],
        "status":file["status"],"patch":file["patch"]})
            })
            .collect(),
        sha(&full["merge_base_commit"]["sha"]).ok(),
    ))
}

fn missing_patch(file: &V) -> bool {
    !file["patch"].is_string() && !file["snapshot_delta"].is_object()
}

async fn recover(
    tree: Option<&checkout::Checkout>,
    base: Option<&str>,
    files: &mut [V],
    limit: usize,
) {
    if let (Some(tree), Some(base)) = (tree, base) {
        let mut remaining = limit;
        for file in files.iter_mut().filter(|f| missing_patch(f)) {
            if remaining == 0 {
                break;
            }
            tree.recover(base, file, remaining).await;
            remaining = remaining.saturating_sub(file.to_string().len());
        }
    }
}

pub(super) async fn collect(run: &V) -> Result<V> {
    let limit = budget::evidence(run);
    let (repo, n) = coordinate(run["target"].as_str().context("Missing PR")?)?;
    let pin = &run["pin"];
    let base = sha(&pin["base"])?;
    let head = sha(&pin["head"])?;
    let comparison = sha(&pin["comparison"])?;
    let replay = pin["replay"] == true;
    let pr = get(&format!("repos/{repo}/pulls/{n}")).await?;
    check_repo(&pr, repo)?;
    if !replay {
        ensure!(
            pr["state"] == "open" || pin["closed"] == true,
            "Pull request closed"
        );
        ensure!(
            pr["head"]["sha"] == head && pr["base"]["sha"] == base,
            "PR changed after preview. Preview again."
        );
    }
    let (checkout, prior, (ci, mut annotations, partial), remote) = tokio::join!(
        checkout::Checkout::fetch(repo, &base, &head, replay),
        async {
            if replay {
                Ok(V::Null)
            } else {
                discussion(repo, n).await
            }
        },
        checks(repo, &head),
        async {
            if replay {
                Ok((Vec::new(), None))
            } else {
                github_diff(repo, &base, &head, false).await
            }
        }
    );
    let mut gaps = vec![];
    let checkout = checkout.ok();
    if checkout.is_none() {
        gaps.push("Pinned checkout unavailable. Absence and replacement claims are based only on the diff.");
    }
    let (mut patch, diff_base) = if replay {
        checkout
            .as_ref()
            .context("Replay requires a checkout of both approved revisions")?
            .local_diff(true, limit)
            .await?
    } else {
        match remote {
            Ok(files) => files,
            Err(error) => {
                checkout
                    .as_ref()
                    .context(error)?
                    .local_diff(false, limit)
                    .await?
            }
        }
    };
    if !replay {
        recover(checkout.as_ref(), diff_base.as_deref(), &mut patch, limit).await;
    }
    let paths = patch
        .iter()
        .map(|f| {
            f["path"]
                .as_str()
                .filter(|path| valid_path(path))
                .context("Unsupported changed path")
        })
        .collect::<Result<BTreeSet<_>>>()?;
    ensure!(paths.len() == patch.len(), "Duplicate changed files");
    if !replay && Some(patch.len() as u64) != pr["changed_files"].as_u64() {
        gaps.push("File list incomplete")
    }
    let missing = patch
        .iter()
        .filter(|f| missing_patch(f))
        .map(|f| &f["path"])
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        gaps.push("Binary or omitted patches")
    }
    let structured: Vec<_> = patch
        .iter()
        .filter(|f| f["snapshot_delta"].is_object())
        .map(|f| &f["path"])
        .collect();
    let census = json!({"structured_snapshots":structured,"reported":if replay {json!(patch.len())}else{pr["changed_files"].clone()},
        "observed":patch.len(),"unreviewable":missing});
    let delta = if run["delta"] == true {
        let (mut files, _) = github_diff(repo, &comparison, &head, true).await?;
        if files.len() >= 300 {
            gaps.push("Delta incomplete")
        }
        // A merge from the base branch can add unrelated changes since
        // the last review. Keep the delta inside the full PR's file set.
        let mut names = paths.clone();
        names.extend(patch.iter().filter_map(|file| file["old_path"].as_str()));
        files.retain(|file| {
            ["path", "old_path"]
                .iter()
                .any(|key| file[*key].as_str().is_some_and(|name| names.contains(name)))
        });
        recover(checkout.as_ref(), Some(&comparison), &mut files, limit).await;
        if files.iter().any(missing_patch) && !gaps.contains(&"Delta incomplete") {
            gaps.push("Delta incomplete");
        }
        ensure!(!files.is_empty(), "No PR files changed since your review");
        V::Array(files)
    } else {
        V::Null
    };
    let prior = match prior {
        Ok(p) => {
            if !replay {
                if ["comments", "reviews", "reviewThreads"]
                    .iter()
                    .any(|k| p[*k]["pageInfo"]["hasPreviousPage"] == true)
                    || p["reviewThreads"]["nodes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|r| r["comments"]["pageInfo"]["hasPreviousPage"] == true)
                {
                    gaps.push("Prior discussion truncated")
                }
            }
            p
        }
        Err(_) => {
            gaps.push("Prior discussion unavailable");
            V::Null
        }
    };
    if partial {
        gaps.push("CI incomplete")
    }
    if let Some(rows) = annotations.as_array_mut() {
        rows.retain(|v| v["path"].as_str().is_some_and(|s| paths.contains(s)));
    }
    let rules = if let Some(tree) = &checkout {
        tree.rules(&paths, limit).await.unwrap_or_default()
    } else {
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
        .and_then(|s| String::from_utf8(s).ok());
        rules.map(|s| json!({"AGENTS.md":s})).unwrap_or_default()
    };
    if rules.is_null() {
        gaps.push("Base revision guidance unavailable");
    }
    let candidates = if run["input"]["review_plan"]["ledger"] == true {
        removed(&patch, limit)
    } else {
        V::Null
    };
    if diff_base.is_none() {
        gaps.push("Comparison merge base unavailable. Old-side references cannot be verified");
    }
    let evidence = json!({
        "diff_base":diff_base,"old_file_context":null,
        "base":base,"head":head,"comparison":comparison,"replay":replay,"title":pr["title"],"intent":pr["body"],
        "prior":prior,"ci":ci,"ci_annotations":annotations,"rules":rules,"patch":patch,"delta":delta,
        "checkout":checkout.as_ref().map(|c|&c.head),"changed_file_context":null,"census":census,"removed_candidates":candidates
    });
    let mut evidence = fit(evidence, gaps, limit)?;
    if let Some(tree) = &checkout {
        add_context(tree, &mut evidence, limit).await?;
    }
    Ok(evidence)
}

async fn add_context(tree: &checkout::Checkout, evidence: &mut V, limit: usize) -> Result<()> {
    let paths: BTreeSet<_> = evidence["removed_candidates"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["path"].as_str())
        .filter(|s| valid_path(s))
        .map(str::to_owned)
        .collect();
    if let Some(base) = evidence["diff_base"].as_str().filter(|_| !paths.is_empty()) {
        let remaining = limit.saturating_sub(evidence.to_string().len());
        let mut old = tree
            .context(base, paths.iter().map(String::as_str), remaining)
            .await;
        if paths.iter().any(|p| !old[p].is_string()) {
            let gap =
                "Some old-side candidate files unavailable. Check the removed lines in the patch";
            evidence["gaps"].as_array_mut().unwrap().push(json!(gap));
            // Keep space for the coverage notice even at a tight boundary.
            let available = limit.saturating_sub(evidence.to_string().len()) + 2;
            while old.to_string().len() > available {
                let Some(key) = old.as_object().unwrap().keys().last().cloned() else {
                    break;
                };
                old.as_object_mut().unwrap().remove(&key);
            }
        }
        evidence["old_file_context"] = old;
    }
    // Spend only the remaining bytes on supplementary new-side context.
    // Prefer replacements for removed behavior, then other changed sources.
    let mut names: Vec<_> = evidence["patch"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| {
            f["patch"].is_string() && !matches!(f["status"].as_str(), Some("removed" | "D"))
        })
        .filter_map(|f| f["path"].as_str())
        .collect();
    names.sort_by_key(|p| !paths.contains(*p));
    let remaining = limit.saturating_sub(evidence.to_string().len());
    let context = tree.context(&tree.head, names.into_iter(), remaining).await;
    evidence["changed_file_context"] = context;
    check_size(evidence, limit)
}

fn fit(mut evidence: V, mut gaps: Vec<&str>, limit: usize) -> Result<V> {
    evidence["gaps"] = json!(gaps);
    // A few verbose check summaries can crowd out the entire discussion
    // and checkout. Keep check names, conclusions and annotations ahead
    // of free-form logs when evidence is near the worker limit.
    if evidence.to_string().len() > limit {
        let mut omitted = false;
        for check in evidence["ci"].as_array_mut().into_iter().flatten() {
            omitted |= check["summary"].take().is_string();
        }
        if omitted {
            gaps.push("CI summaries omitted for size");
            evidence["gaps"] = json!(gaps);
        }
    }
    if evidence.to_string().len() > limit {
        let prior = &mut evidence["prior"];
        let mut abridged = false;
        for key in ["reviews", "comments", "reviewThreads"] {
            if let Some(rows) = prior.get_mut(key).and_then(|p| p["nodes"].as_array_mut()) {
                for item in rows {
                    abridged |= trim_body(item);
                    for comment in item
                        .get_mut("comments")
                        .and_then(|c| c["nodes"].as_array_mut())
                        .into_iter()
                        .flatten()
                    {
                        abridged |= trim_body(comment);
                    }
                }
            }
        }
        if abridged {
            gaps.push("Prior discussion abridged");
            evidence["gaps"] = json!(gaps);
        }
    }
    for field in ["prior", "ci", "ci_annotations"] {
        if evidence.to_string().len() <= limit {
            break;
        }
        if !evidence[field].is_null() {
            evidence[field] = V::Null;
            gaps.push(match field {
                "prior" => "Prior discussion omitted for size",
                "ci" => "CI details omitted for size",
                "ci_annotations" => "CI annotations omitted for size",
                _ => unreachable!(),
            });
            evidence["gaps"] = json!(gaps);
        }
    }
    let candidates = &evidence["removed_candidates"];
    if let Some(items) = candidates["items"].as_array()
        && (items.len() < candidates["total"].as_u64().unwrap_or_default() as usize
            || evidence.to_string().len() > limit)
    {
        let items = evidence["removed_candidates"]["items"].take();
        evidence["removed_candidates"]["items"] = json!([]);
        gaps.push("Behavior ledger candidate list truncated");
        evidence["gaps"] = json!(gaps);
        let mut remaining = limit.saturating_sub(evidence.to_string().len());
        let kept = evidence["removed_candidates"]["items"]
            .as_array_mut()
            .unwrap();
        for item in items.as_array().unwrap() {
            let cost = item.to_string().len() + usize::from(!kept.is_empty());
            if cost > remaining {
                break;
            }
            remaining -= cost;
            kept.push(item.clone());
        }
    }
    check_size(&evidence, limit)?;
    Ok(evidence)
}

fn trim_body(item: &mut V) -> bool {
    if let Some(body) = item["body"]
        .as_str()
        .filter(|s| s.chars().nth(600).is_some())
    {
        item["body"] = json!(body.chars().take(600).collect::<String>());
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_candidate_list_keeps_unique_ids() {
        let result = removed(
            &[
                json!({"path":"a","patch":format!("@@ -1,53 +0,0 @@\n{}", "-// invariant\n".repeat(53))}),
            ],
            256 * 1024,
        );
        assert_eq!(result["total"], 53);
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 53);
        let evidence = json!({"patch":"x".repeat(165000),"removed_candidates":result});
        let full = fit(evidence.clone(), vec![], 256 * 1024).unwrap();
        assert_eq!(full["removed_candidates"], result);
        let small = fit(evidence.clone(), vec![], 167000).unwrap();
        assert_eq!(small["removed_candidates"]["total"], 53);
        assert!(
            (1..53).contains(
                &small["removed_candidates"]["items"]
                    .as_array()
                    .unwrap()
                    .len()
            )
        );
        assert_eq!(
            small["gaps"],
            json!(["Behavior ledger candidate list truncated"])
        );
        assert!(small.to_string().len() <= 167000);
        assert!(fit(evidence, vec![], 160000).is_err());
        assert_eq!(
            items
                .iter()
                .map(|i| i["id"].as_str().unwrap())
                .collect::<BTreeSet<_>>()
                .len(),
            items.len()
        );
    }
    #[test]
    fn removal_candidates_use_old_side_and_ignore_readded_guards() {
        let patch = json!({"path":"src/lib.rs","old_path":"lib.rs","patch":"@@ -10,4 +10,2 @@\n unchanged\n-if allowed() {\n-// signed in only\n-assert!(denied);\n+if allowed() {"});
        let result = removed(&[patch], 256 * 1024);
        assert_eq!(result["total"], 2);
        assert_eq!(result["items"][0]["path"], "lib.rs");
        assert_eq!(result["items"][0]["old_line"], 12);
        assert_eq!(result["items"][1]["kind"], "test");
    }
}
