//! Git inspector. Keep the periodic read to porcelain status alone. Branches,
//! sibling checkouts, line counts and close assessment are requested separately.
use super::{FORMAT, STATUS, param, run};
use crate::{git, launch::worktree::location, provider, rex};
use anyhow::{Context, Result, ensure};
use caseless::Caseless;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

fn fold(text: &str) -> String {
    text.chars().default_case_fold().collect()
}

pub(crate) fn parse(raw: &str, find: &str) -> Result<Value> {
    let mut headers = HashMap::new();
    let mut parts = raw.split('\0');
    let mut rows = Vec::new();
    let (mut staged, mut unstaged, mut untracked, mut conflicts, mut total) = (0, 0, 0, 0, 0);
    let search = fold(find);
    let words: Vec<_> = search.split_whitespace().collect();
    while let Some(part) = parts.next() {
        let Some((kind, rest)) = part.split_once(' ') else {
            continue;
        };
        let n = match kind {
            "#" => {
                if let Some((key, val)) = rest.split_once(' ') {
                    headers.insert(key, val);
                }
                continue;
            }
            "?" => 1,
            "1" => 8,
            "2" => 9,
            "u" => 10,
            _ => continue,
        };
        let fields: Vec<_> = rest.splitn(n, ' ').collect();
        ensure!(fields.len() == n, "Incomplete Git status.");
        let path = fields[n - 1];
        let original = if kind == "2" {
            parts.next().context("Missing rename source.")?
        } else {
            ""
        };
        let xy = if kind == "?" { ".?" } else { fields[0] };
        ensure!(xy.is_ascii() && xy.len() == 2, "Invalid Git status.");
        let (index, worktree) = xy.split_at(1);
        match kind {
            "u" => conflicts += 1,
            "?" => untracked += 1,
            _ => {
                staged += i32::from(index != ".");
                unstaged += i32::from(worktree != ".");
            }
        }
        total += 1;
        let name = fold(path);
        let old = fold(original);
        if words.iter().all(|w| name.contains(w) || old.contains(w)) {
            rows.push((
                (kind != "u", kind == "?", index == ".", name, path),
                original,
                index,
                worktree,
                fields,
            ));
        }
    }
    rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let matches = rows.len();
    let files: Vec<_> = rows
        .into_iter()
        .take(120)
        .map(
            |((normal, new, _, _, path), original, index, worktree, fields)| {
                let kind = if !normal {
                    "conflict"
                } else if new {
                    "untracked"
                } else {
                    "tracked"
                };
                let mut row = json!({"kind":kind,"path":path,"index":index,"worktree":worktree});
                if !original.is_empty() {
                    row["original"] = json!(original);
                }
                if !normal {
                    row["missing_stages"] = json!(
                        ["base", "ours", "theirs"]
                            .into_iter()
                            .zip(&fields[2..5])
                            .filter_map(|(side, mode)| (*mode == "000000").then_some(side))
                            .collect::<Vec<_>>()
                    );
                }
                row
            },
        )
        .collect();
    let branch = headers.get("branch.head").copied();
    let detached = branch == Some("(detached)");
    let counts = headers
        .get("branch.ab")
        .and_then(|v| v.strip_prefix('+')?.split_once(" -"))
        .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)));
    let mut result = json!({"detached":detached,"branch":branch.filter(|_|!detached),
        "revision":headers.get("branch.oid").filter(|s|git::revision(s)),
        "upstream":headers.get("branch.upstream"),"ahead":counts.map(|v|v.0),"behind":counts.map(|v|v.1),
        "staged":staged,"unstaged":unstaged,"untracked":untracked,"conflicts":conflicts,
        "total":total,"files":files});
    if !find.is_empty() {
        result["file_matches"] = json!(matches);
    }
    Ok(result)
}

pub(crate) async fn branches(root: &Path, repo: &Value) -> Result<Value> {
    let output = run(
        root,
        &[
            "for-each-ref",
            "--count=4001",
            "--format=%(refname)%00%(symref)",
            "refs/heads/",
            "refs/remotes/",
        ],
        1024 * 1024,
        3,
    )
    .await?;
    let current = repo["branch"].as_str().map(|v| format!("refs/heads/{v}"));
    let upstream = repo["upstream"]
        .as_str()
        .map(|v| format!("refs/remotes/{v}"));
    let mut nearby = HashSet::<&str>::from_iter(upstream.as_deref());
    let mut options = Vec::new();
    let mut default = None;
    let mut records = output.lines();
    for row in records.by_ref().take(4000) {
        let Some((name, dest)) = row.split_once('\0') else {
            continue;
        };
        if !dest.is_empty() {
            nearby.insert(dest);
            if name == "refs/remotes/origin/HEAD"
                && (dest.starts_with("refs/remotes/") || dest.starts_with("refs/heads/"))
            {
                default = Some(dest);
            }
        } else if Some(name) != current.as_deref() {
            options.push(name);
        }
    }
    let default = default.or_else(|| {
        ["refs/heads/main", "refs/heads/master"]
            .into_iter()
            .find(|name| Some(*name) == current.as_deref() || options.contains(name))
    });
    let options: Vec<_> = options
        .into_iter()
        .map(|name| json!({"reference":name,"suggested":nearby.contains(name)}))
        .collect();
    Ok(
        json!({"current":current,"default":default,"options":options,"limited":records.next().is_some()}),
    )
}

pub(crate) fn records(output: &str) -> impl Iterator<Item = HashMap<&str, &str>> {
    output.split("\0\0").filter(|r| !r.is_empty()).map(|r| {
        r.split('\0')
            .map(|f| f.split_once(' ').unwrap_or((f, "")))
            .collect()
    })
}
fn checkouts(root: &Path, output: &str) -> Value {
    let mut options = Vec::new();
    for fields in records(output) {
        let Some(&path) = fields.get("worktree") else {
            continue;
        };
        if !Path::new(path).is_absolute() || Path::new(path) == root {
            continue;
        }
        if options.len() == 120 {
            return json!({"options":options,"limited":true});
        }
        let bare = fields.contains_key("bare");
        let branch = fields
            .get("branch")
            .map(|v| v.strip_prefix("refs/heads/").unwrap_or(v));
        let available = !bare
            && !fields.contains_key("prunable")
            && !path.contains('�')
            && Path::new(path).is_dir();
        options.push(json!({"path":path,"branch":branch,"revision":fields.get("HEAD").filter(|v|git::revision(v)),
            "bare":bare,"locked":fields.contains_key("locked"),"available":available}));
    }
    json!({"options":options,"limited":false})
}

pub(crate) async fn assess(root: &Path, output: &str, repo: &Value, base: &Value) -> Result<Value> {
    let exact = root.canonicalize()?;
    let locked = records(output)
        .find(|f| f.get("worktree").copied() == exact.to_str())
        .map(|f| f.contains_key("locked"));
    let mut result = json!({"locked":locked,"base":base,"merged":null});
    if let (Some(default), Some(revision)) = (base.as_str(), repo["revision"].as_str()) {
        let name = default
            .strip_prefix("refs/remotes/origin/")
            .or_else(|| default.strip_prefix("refs/heads/"))
            .unwrap_or(default);
        for prefix in ["refs/remotes/origin/", "refs/heads/"] {
            let reference = format!("{prefix}{name}");
            let mut cmd = git::command(root)?;
            cmd.args(["show-ref", "--hash", "--verify", "--", &reference]);
            let bytes = provider::output(cmd, 1024, 2, true).await?;
            let target = std::str::from_utf8(&bytes)?.trim();
            if !git::revision(target) {
                continue;
            }
            let mut cmd = git::command(root)?;
            cmd.args([
                "--no-replace-objects",
                "merge-base",
                "--all",
                revision,
                target,
            ]);
            let common =
                provider::bounded(cmd, 65536, 3, |code| matches!(code, Some(0 | 1))).await?;
            let merged = std::str::from_utf8(&common)?.lines().any(|v| v == revision);
            if merged || result["merged"].is_null() {
                result["merged"] = json!(merged);
                result["base"] = json!(reference);
            }
            if merged {
                break;
            }
        }
    }
    Ok(result)
}

fn numstat(raw: &str) -> Result<HashMap<&str, [u64; 3]>> {
    let mut counts = HashMap::new();
    let mut records = raw.split_terminator('\0');
    let error = "Git returned an incomplete line count.";
    while let Some(row) = records.next() {
        let mut cols = row.splitn(3, '\t');
        let added = cols.next().context(error)?;
        let removed = cols.next().context(error)?;
        let mut path = cols.next().context(error)?;
        if path.is_empty() {
            records.next().filter(|s| !s.is_empty()).context(error)?;
            path = records.next().filter(|s| !s.is_empty()).context(error)?;
        }
        let count = if added == "-" && removed == "-" {
            [0, 0, 1]
        } else {
            [added.parse()?, removed.parse()?, 0]
        };
        counts.insert(path, count);
    }
    Ok(counts)
}
fn stats([added, removed, binary]: [u64; 3]) -> Value {
    json!({"added":added,"removed":removed,"binary":binary})
}
async fn lines(root: &Path, repo: &mut Value) -> Result<Value> {
    let mut result = json!({});
    for (scope, field) in [("staged", "index"), ("unstaged", "worktree")] {
        let mut total = [0u64; 3];
        if repo[scope] != 0 {
            let mut args = vec![
                "diff",
                "--numstat",
                "-z",
                "--diff-filter=ACDMRTXB",
                "--ignore-submodules=none",
            ];
            args.extend(FORMAT);
            if scope == "staged" {
                args.push("--cached");
            }
            args.push("--");
            let raw = run(root, &args, STATUS, 3).await?;
            let counts = numstat(&raw)?;
            for values in counts.values() {
                for i in 0..3 {
                    total[i] = total[i]
                        .checked_add(values[i])
                        .context("Invalid line count.")?;
                }
            }
            for file in repo["files"]
                .as_array_mut()
                .context("Missing Git status.")?
            {
                if file["kind"] == "tracked"
                    && file[field] != "."
                    && let Some(&count) = counts.get(param(file, "path"))
                {
                    file[format!("{scope}_lines")] = stats(count);
                }
            }
        }
        result[scope] = stats(total);
    }
    Ok(result)
}

pub(super) async fn read(state: &Path, data: &Value) -> Result<axum::response::Response> {
    use axum::response::IntoResponse;
    let address = (
        rex::target("session", data["session"].as_str())?,
        rex::target("block", data["block"].as_str())?,
    );
    let close = data["assess_close"] == "1";
    let directory = location(state, &address, close).await?;
    let find = param(data, "find");
    ensure!(
        find.chars().count() <= 160 && !find.contains('\0'),
        "Search for a file using up to 160 characters."
    );
    let mut result = json!({"directory":directory,"repository":null});
    if let Some(cwd) = directory
        && let Some([root, admin, common]) = git::paths(&cwd).await?
    {
        let linked = admin.canonicalize()? != common.canonicalize()?;
        let raw = run(
            &root,
            &[
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
            STATUS,
            3,
        )
        .await?;
        let find = find.to_owned();
        let mut repo = tokio::task::spawn_blocking(move || parse(&raw, &find)).await??;
        repo["root"] = json!(root);
        repo["linked"] = json!(linked);
        let show = data["branches"] == "1";
        let siblings = data["checkouts"] == "1";
        let mut base = None;
        if show || close && linked {
            match branches(&root, &repo).await {
                Ok(options) => {
                    if close && linked {
                        base = Some(options["default"].clone());
                    }
                    if show {
                        repo["branches"] = options;
                    }
                }
                Err(e) => {
                    if show {
                        repo["branch_error"] = json!(e.to_string());
                    }
                    if close {
                        repo["close_error"] = json!(e.to_string());
                    }
                }
            }
        }
        if siblings || base.is_some() {
            match run(
                &root,
                &["worktree", "list", "--porcelain", "-z"],
                1024 * 1024,
                3,
            )
            .await
            {
                Ok(output) => {
                    if siblings {
                        repo["checkouts"] = checkouts(&root, &output);
                    }
                    if let Some(base) = base {
                        match assess(&root, &output, &repo, &base).await {
                            Ok(value) => repo["close_assessment"] = value,
                            Err(e) => repo["close_error"] = json!(e.to_string()),
                        }
                    }
                }
                Err(e) => {
                    if siblings {
                        repo["checkout_error"] = json!(e.to_string());
                    }
                    if base.is_some() {
                        repo["close_error"] = json!(e.to_string());
                    }
                }
            }
        }
        if data["lines"] == "1" {
            match lines(&root, &mut repo).await {
                Ok(value) => repo["lines"] = value,
                Err(e) => repo["line_error"] = json!(e.to_string()),
            }
        }
        result["repository"] = repo;
    }
    Ok(axum::Json(result).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_is_after_counting_and_before_truncation() {
        let mut input = String::from("# branch.head feature\0# branch.ab +2 -3\0");
        for i in 0..130 {
            input.push_str(&format!("? a{i}\0"));
        }
        input.push_str("2 RM N... 100644 100644 100644 123 456 R095 Straße\nneu\0alt\0");
        let result = parse(&input, "STRASSE ALT").unwrap();
        assert_eq!(result["files"].as_array().unwrap().len(), 1);
        assert_eq!(result["total"], 131);
        assert_eq!(result["ahead"], 2);
        assert_eq!(result["behind"], 3);
        assert_eq!(result["staged"], 1);
        assert_eq!(result["unstaged"], 1);
        assert_eq!(
            parse(&input, "").unwrap()["files"]
                .as_array()
                .unwrap()
                .len(),
            120
        );
    }
    #[test]
    fn rename_and_binary_counts_use_destination() {
        let counts = numstat("-\t-\t\0before\0after\0").unwrap();
        assert_eq!(counts["after"], [0, 0, 1]);
        assert!(numstat("1\t2\t\0before\0").is_err());
    }
}
