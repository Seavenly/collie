//! Explicit, two-step delivery of a *pending* GitHub review. Neither JS
//! nor provider output can submit a review or replace an existing draft.
//! A lost reply leaves a durable claim. Recovery only inspects GitHub.
use super::*;
use std::sync::LazyLock;
use tokio::process::Command;

pub(in crate::workflows) fn private_text(value: &str) -> bool {
    static CREDENTIAL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r#"(?x)
          -----BEGIN[\x20A-Z]*PRIVATE\x20KEY-----
        | \b(?:AKIA|ASIA)[0-9A-Z]{16}\b
        | \b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,})\b
        | \bxox[abposr]-[A-Za-z0-9-]{10,}\b
        | \b[sr]k_live_[A-Za-z0-9]{16,}\b
        | \bAIza[0-9A-Za-z_-]{35}\b
        | \beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}
        | (?i:\b(?:api[_-]?key|secret|token|passw(?:or)?d|client[_-]?secret)\b["']?\s*[:=]\s*["'][^"'\s]{16,}["'])
        "#).expect("Credential patterns")
    });
    CREDENTIAL.is_match(value)
}

pub(super) fn payload(view: &V) -> Result<V> {
    let count = view["draft_total"]
        .as_u64()
        .context("Missing comment count")?;
    let mut body = format!(
        "**{count} review finding{}**",
        if count == 1 { "" } else { "s" }
    );
    let mut comments = vec![];
    let mut folded = vec![];
    for f in view["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["in_draft"] == true)
    {
        let path = f["path"].as_str().context("Missing finding path")?;
        let line = f["line"].as_u64().context("Missing line number")?;
        let tier = f["tier"].as_str().context("Invalid severity")?;
        let text = f["body"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 8192)
            .context("Edit empty or oversized comment before posting")?;
        ensure!(valid_path(path) && line > 0, "Invalid draft location");
        ensure!(
            !private_text(text) && !private_text(path),
            "Potential credential in a comment. Describe its location without quoting it."
        );
        let content = format!("**[{tier}]**\n\n{text}");
        if f["context"].is_string() {
            comments.push(json!({"path":path,"line":line,"side":"RIGHT","body":content}));
        } else {
            let literal = path.replace('`', "'");
            folded.push(format!(
                "- `{literal}:{line}` **[{tier}]** {}",
                text.replace(['\r', '\n'], " ")
            ));
        }
    }
    if !folded.is_empty() {
        body.push_str("\n\n## Comments outside the diff\n\n");
        body.push_str(&folded.join("\n"));
    }
    ensure!(
        body.len() <= 60000,
        "Reduce the number or length of comments outside the diff"
    );
    let payload = json!({"commit_id":sha(&view["head"])?,"body":body,"comments":comments});
    ensure!(
        payload.to_string().len() <= 512 * 1024,
        "Draft exceeds the size limit"
    );
    Ok(payload)
}

struct Remote {
    user: u64,
    pending: bool,
    found: Option<u64>,
}

async fn remote(run: &V, marker: Option<&str>) -> Result<Remote> {
    let (repo, n) = coordinate(run["target"].as_str().context("Missing PR")?)?;
    let account = get("user").await?;
    let user = account["id"].as_u64().context("GitHub login unavailable")?;
    let mut pending = false;
    let mut found = None;
    for page in 1..=20 {
        let comments = get(&format!(
            "repos/{repo}/pulls/{n}/reviews?per_page=100&page={page}"
        ))
        .await?;
        let rows = comments
            .as_array()
            .context("Cannot confirm pending reviews")?;
        for review in rows.iter().filter(|item| item["user"]["id"] == user) {
            if review["state"] == "PENDING" {
                pending = true;
            }
            if let Some(token) = marker
                && review["commit_id"] == run["pin"]["head"]
                && review["body"].as_str().is_some_and(|s| s.contains(token))
            {
                found = review["id"].as_u64();
            }
        }
        if rows.len() < 100 {
            return Ok(Remote {
                user,
                pending,
                found,
            });
        }
    }
    bail!("Review list too long to confirm pending state")
}

async fn check(run: &V) -> Result<u64> {
    let status = remote(run, None).await?;
    ensure!(
        !status.pending,
        "You already have a pending review on this PR. Edit or discard it in GitHub first."
    );
    ensure!(
        fresh(run, &run["pin"]).await?,
        "PR closed or changed. Run a fresh review."
    );
    Ok(status.user)
}

fn check_revision(run: &V, q: &V) -> Result<()> {
    ensure!(
        run["revision"] == q["revision"],
        "Report changed. Preview the draft again."
    );
    Ok(())
}

fn receipt_marker(id: &str) -> String {
    format!("<!-- flock-review:{id} -->")
}

// GitHub anchors against the PR files, even for a delta review. A compare
// response or local diff can include lines omitted from that surface.
// Recompute the same payload before reserving the send. The receipt binds
// the placement of every comment as well as its text.
async fn candidate(v: &V) -> Result<V> {
    let mut view = report::rendered(v)?;
    ensure!(
        view["draft_blockers"]
            .as_array()
            .is_some_and(|a| a.is_empty()),
        "Draft unavailable: {}",
        view["draft_blockers"]
    );
    let (repo, n) = coordinate(v["target"].as_str().context("Missing PR")?)?;
    let mut unresolved: Vec<_> = view["findings"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .filter(|f| f["in_draft"] == true && f["context"].is_string())
        .collect();
    // GitHub lists at most 3000 PR files. Anything outside that list
    // must also be sent in the body.
    for page in 1..=30 {
        if unresolved.is_empty() {
            break;
        }
        let files = get(&format!(
            "repos/{repo}/pulls/{n}/files?per_page=100&page={page}"
        ))
        .await?;
        let rows = files
            .as_array()
            .context("Cannot verify PR comment locations")?;
        let patches = V::Array(
            rows.iter()
                .map(|row| {
                    json!({
                        "path":row["filename"], "patch":row["patch"]
                    })
                })
                .collect(),
        );
        unresolved.retain(|f| {
            anchor(
                &patches,
                f["path"].as_str().unwrap(),
                f["line"].as_u64().unwrap(),
            )
            .is_none()
        });
        if rows.len() < 100 {
            break;
        }
    }
    for finding in unresolved {
        finding["context"] = V::Null;
    }
    payload(&view)
}

async fn preview(root: &Path, q: &V, v: &V) -> Result<V> {
    check_revision(v, q)?;
    let mut payload = candidate(v).await?;
    let marker = receipt_marker(&uuid::Uuid::new_v4().to_string());
    payload["body"] = json!(format!("{}\n\n{marker}", payload["body"].as_str().unwrap()));
    let user = check(v).await?;
    let receipt = uuid::Uuid::new_v4().to_string();
    let expires = now() + 600;
    let seal = json!({"review":v["id"],"revision":v["revision"],"digest":hash(&payload),"user":user,"marker":marker});
    let mut c = db(root)?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    check_revision(&report::run(&tx, v["id"].as_str().unwrap())?, q)?;
    tx.execute(
        "DELETE FROM previews WHERE expires<=? OR json_extract(pin,'$.review')=?",
        params![now(), v["id"].as_str()],
    )?;
    tx.execute(
        "INSERT INTO previews(receipt,pin,expires) VALUES(?,?,?)",
        params![receipt, seal.to_string(), expires],
    )?;
    tx.commit()?;
    Ok(
        json!({"id":v["id"],"target":v["target"],"revision":v["revision"],"receipt":receipt,
        "expires":expires,"payload":payload,"pending_only":true,"account":user}),
    )
}

fn reserve(root: &Path, q: &V, v: &V, user: u64, mut body: V) -> Result<(V, String)> {
    let receipt = q["receipt"]
        .as_str()
        .context("Preview a pending draft first")?;
    let id = v["id"].as_str().unwrap();
    let mut c = db(root)?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut current = report::run(&tx, id)?;
    check_revision(&current, q)?;
    let raw: String = tx
        .query_row(
            "SELECT pin FROM previews WHERE receipt=? AND expires>?",
            params![receipt, now()],
            |row| row.get(0),
        )
        .context("Draft preview expired or already used")?;
    let seal: V = serde_json::from_str(&raw)?;
    let marker = seal["marker"]
        .as_str()
        .context("Expected a draft receipt")?;
    body["body"] = json!(format!("{}\n\n{marker}", body["body"].as_str().unwrap()));
    ensure!(
        seal["review"] == id
            && seal["revision"] == current["revision"]
            && seal["user"] == user
            && seal["digest"] == hash(&body),
        "Draft, account or report changed. Preview again."
    );
    // Serialize sends to a PR across windows, including two different runs.
    let other: Option<String> = tx
        .query_row(
            "SELECT id FROM runs WHERE json_valid(body)
          AND lower(json_extract(body,'$.target'))=lower(?)
          AND json_extract(body,'$.review_delivery.user')=?
          AND json_extract(body,'$.review_delivery.state') IN ('sending','unknown') LIMIT 1",
            params![v["target"].as_str(), user],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(other) = other {
        bail!("Check the unfinished GitHub delivery for review {other} first");
    }
    tx.execute("DELETE FROM previews WHERE receipt=?", [receipt])?;
    current["review_delivery"] = json!({"state":"sending","started":now(),"user":user,"marker":marker,"digest":seal["digest"]});
    write(&tx, &mut current)?;
    tx.commit()?;
    Ok((body, marker.to_owned()))
}

async fn post(v: &V, body: &V, user: u64) -> Result<u64> {
    let (repo, n) = coordinate(v["target"].as_str().unwrap())?;
    let mut cmd = Command::new(host::executable("gh").context("GitHub CLI unavailable")?);
    cmd.env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .args([
            "api",
            "--hostname",
            "github.com",
            "--method",
            "POST",
            "--input",
            "-",
            &format!("repos/{repo}/pulls/{n}/reviews"),
        ]);
    // Intentionally no event field. Only a pending review may be created.
    let bytes = provider::exchange(
        cmd,
        Some(body.to_string().as_bytes()),
        1 << 20,
        30,
        |code| code == Some(0),
    )
    .await?;
    let posted: V = serde_json::from_slice(&bytes)?;
    ensure!(
        posted["state"] == "PENDING"
            && posted["user"]["id"] == user
            && posted["commit_id"] == body["commit_id"],
        "GitHub did not confirm the pending review"
    );
    posted["id"].as_u64().context("Missing pending review id")
}

fn finish(root: &Path, id: &str, marker: &str, state: &str, remote_id: Option<u64>) -> Result<V> {
    let mut c = db(root)?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut current = report::run(&tx, id)?;
    ensure!(
        current["review_delivery"]["marker"] == marker
            && matches!(
                current["review_delivery"]["state"].as_str(),
                Some("sending" | "unknown")
            ),
        "This delivery has already been resolved"
    );
    if let Some(number) = remote_id {
        let (repo, n) = coordinate(current["target"].as_str().unwrap())?;
        let url = format!("https://github.com/{repo}/pull/{n}#pullrequestreview-{number}");
        current["review_delivery"]["url"] = json!(url);
        current["review_delivery"]["id"] = json!(number);
    }
    if state == "cleared" {
        current["review_delivery"] = V::Null;
    } else {
        current["review_delivery"]["state"] = json!(state);
    }
    write(&tx, &mut current)?;
    tx.commit()?;
    let mut result = json!({"id":id,"state":state,"revision":current["revision"],"delivery":current["review_delivery"],"url":current["review_delivery"]["url"]});
    if let Err(error) = report::publish(root, id) {
        result["warning"] = json!(format!("Local export failed: {error}"));
    }
    Ok(result)
}

async fn reconcile(root: &Path, q: &V, v: &V) -> Result<V> {
    check_revision(v, q)?;
    let delivery = &v["review_delivery"];
    let marker = delivery["marker"].as_str().context("No pending delivery")?;
    ensure!(
        matches!(delivery["state"].as_str(), Some("sending" | "unknown")),
        "Already reconciled"
    );
    let result = remote(v, Some(marker)).await?;
    ensure!(
        delivery["user"] == result.user,
        "Use the original GitHub account"
    );
    let id = v["id"].as_str().unwrap();
    if let Some(found) = result.found {
        return finish(root, id, marker, "recorded", Some(found));
    }
    ensure!(
        !result.pending,
        "GitHub has a pending review. Inspect it before continuing."
    );
    ensure!(
        q["confirm_absent"] == true
            && delivery["started"]
                .as_i64()
                .is_some_and(|t| now() - t > 120),
        "No matching review visible. Check GitHub and confirm absence after two minutes to allow a fresh preview."
    );
    finish(root, id, marker, "cleared", None)
}

pub(super) async fn handle(root: &Path, q: &V, v: &V) -> Result<V> {
    if let Some(owner) = v["owner"].as_str() {
        owner_live(root, owner)?;
    }
    match q["action"].as_str() {
        Some("review_preview_draft") => preview(root, q, v).await,
        Some("review_reconcile") => reconcile(root, q, v).await,
        Some("review_post") => {
            ensure!(
                q["confirm"] == true,
                "Confirm creation of a pending GitHub review"
            );
            check_revision(v, q)?;
            let payload = candidate(v).await?;
            let user = check(v).await?;
            let (body, marker) = reserve(root, q, v, user, payload)?;
            let id = v["id"].as_str().unwrap();
            // After taking the per-PR claim, recheck the repository and
            // account. These failures happen strictly before the write, so
            // we can release the claim without guessing what GitHub did.
            let verify = async {
                ensure!(check(v).await? == user, "GitHub account changed");
                ensure!(
                    !root.join("workflows.disabled").exists(),
                    "Trails disabled on this host"
                );
                if let Some(owner) = v["owner"].as_str() {
                    owner_live(root, owner)?;
                }
                Ok::<_, anyhow::Error>(())
            };
            let ready = tokio::time::timeout(Duration::from_secs(30), verify)
                .await
                .context("Timed out checking the pending review")
                .and_then(|result| result);
            if let Err(error) = ready {
                finish(root, id, &marker, "cleared", None)?;
                return Err(error);
            }
            match post(v, &body, user).await {
                Ok(posted) => finish(root, id, &marker, "pending", Some(posted)),
                Err(error) => {
                    finish(root, id, &marker, "unknown", None)?;
                    bail!(
                        "GitHub delivery uncertain. Check GitHub and reconcile before trying again. {error:#}"
                    )
                }
            }
        }
        _ => bail!("Unknown draft action"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_author_facing_text_reaches_github() {
        let body=payload(&json!({"head":"a".repeat(40),"draft_total":2,"findings":[
            {"path":"a.rs","line":2,"tier":"important","body":"Public","evidence":"Private", "context":"Private","in_draft":true},
            {"path":"b.rs","line":5,"tier":"nit","body":"Moved","in_draft":true},
            {"path":"c.rs","line":3,"tier":"critical","body":"Private","in_draft":false}
        ]})).unwrap();
        assert!(!body.to_string().contains("Private"));
        assert_eq!(body["comments"].as_array().unwrap().len(), 1);
        assert!(body["body"].as_str().unwrap().contains("b.rs:5"));
        assert!(body.get("event").is_none());
    }
    #[test]
    fn catches_high_confidence_credentials_without_blocking_ordinary_prose() {
        assert!(private_text(&format!("ghp_{}", "x".repeat(38))));
        assert!(private_text(&format!("api_key = '{}'", "x".repeat(21))));
        assert!(!private_text("Do not store a private key or token here."));
    }
}
