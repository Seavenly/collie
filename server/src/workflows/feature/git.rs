//! The real Git worktree and its index belong to the controller. A builder
//! sees an exported tree with no Git directory. Candidate, test-only and
//! committed trees are compared by object ID, never by an agent's report.
use super::*;
use std::{os::unix::fs::MetadataExt, process::Command};

fn command(root: &Path) -> Result<Command> {
    let mut cmd = crate::git::command(root)?.into_std();
    cmd.arg("--no-replace-objects")
        .env("GIT_LITERAL_PATHSPECS", "1");
    Ok(cmd)
}
pub(super) fn read(root: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = command(root)?;
    cmd.args(args);
    process::output(cmd).with_context(|| format!("git {} in {}", args[0], root.display()))
}
pub(super) fn repository(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute(),
        "Choose an absolute repository path on the task host"
    );
    let top = read(path, &["rev-parse", "--show-toplevel"])?;
    Ok(fs::canonicalize(top)?)
}
fn repository_id(path: &Path) -> Result<(u64, u64)> {
    let common = read(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let meta = fs::metadata(common)?;
    Ok((meta.dev(), meta.ino()))
}
pub(super) fn revision(path: &Path, base: &str) -> Result<String> {
    ensure!(
        !base.starts_with('-') && !base.contains(['\n', '\r', '\0']) && base.len() <= 512,
        "Invalid feature base"
    );
    let sha = read(
        path,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )?;
    ensure!(crate::git::revision(&sha), "Invalid pinned commit");
    Ok(sha)
}
pub(super) fn pin(repo: &Path, base: &str) -> Result<V> {
    Ok(json!({"identity":repository_id(repo)?,"sha":revision(repo,base)?}))
}
pub(super) fn matches_base(run: &V) -> Result<bool> {
    let repo = Path::new(text(run, "repo")?);
    Ok(
        same_repository(&run["pin"]["identity"], repository_id(repo)?)
            && json!(revision(repo, text(run, "base")?)?) == run["pin"]["sha"],
    )
}
/// A pinned repository is the same one while its Git directory keeps its
/// inode. The device number changes across a macOS restart.
fn same_repository(saved: &V, (_, inode): (u64, u64)) -> bool {
    saved[1].as_u64() == Some(inode)
}
pub(super) fn check_base(run: &Run) -> Result<()> {
    ensure!(
        matches_base(run)?,
        "Repository or base changed. Preview the feature again."
    );
    Ok(())
}
pub(super) fn identity(run: &Run) -> Result<()> {
    let wt = run.tree();
    ensure!(
        repository(&wt)? == wt && same_repository(&run["pin"]["identity"], repository_id(&wt)?),
        "Feature worktree was moved or replaced"
    );
    ensure!(
        read(&wt, &["symbolic-ref", "HEAD"])? == format!("refs/heads/{}", text(run, "branch")?),
        "Feature is on a different branch"
    );
    Ok(())
}
pub(super) fn setup(run: &mut Run) -> Result<()> {
    let wt = run.tree();
    let repo = PathBuf::from(text(run, "repo")?);
    if !wt.exists() {
        check_base(run)?;
        run.checkpoint("Create isolated worktree")?;
        read(
            &repo,
            &[
                "worktree",
                "add",
                "--no-track",
                "-b",
                text(run, "branch")?,
                text(run, "worktree")?,
                text(run, "baseSha")?,
            ],
        )?;
    }
    identity(run)?;
    ensure!(
        revision(&wt, "HEAD")? == run["baseSha"],
        "Feature base changed before setup"
    );
    let gate_file = run.dir().join("gate.json");
    if !gate_file.exists() {
        save_file(&gate_file, &run["gate"].to_string())?;
    }
    check_config(run)?;
    brief::write(run)?;
    gate::baseline(run)?;
    run["baseline"] = json!(true);
    run.status("setup", "ok");
    run.stage("plan")
}
pub(super) fn check_config(run: &Run) -> Result<()> {
    ensure!(
        fs::read_to_string(run.dir().join("gate.json"))? == run["gate"].to_string(),
        "Approved gate configuration changed"
    );
    Ok(())
}
fn alternate(root: &Path, cwd: &Path, index: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = command(root)?;
    cmd.current_dir(cwd)
        .env("GIT_DIR", root.join(".git"))
        .env("GIT_INDEX_FILE", index)
        .env("GIT_WORK_TREE", cwd)
        .args(args);
    process::output(cmd)
}
fn index(root: &Path, tree: &str) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    alternate(root, root, &dir.path().join("index"), &["read-tree", tree])?;
    Ok(dir)
}
pub(super) fn exported(root: &Path, tree: &str, stage: &Path) -> Result<()> {
    fs::create_dir(stage)?;
    let tmp = index(root, tree)?;
    let prefix = format!("--prefix={}/", stage.display());
    alternate(
        root,
        root,
        &tmp.path().join("index"),
        &["checkout-index", "--all", &prefix],
    )?;
    safe_files(stage)
}
fn safe_files(root: &Path) -> Result<()> {
    let mut stack = vec![root.to_path_buf()];
    let mut count = 0;
    while let Some(dir) = stack.pop() {
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "Builder changed its working directory"
        );
        for e in fs::read_dir(&dir)? {
            let e = e?;
            count += 1;
            ensure!(count <= 500_000, "Builder checkout exceeded the file limit");
            let name = e.file_name();
            let name = name
                .to_str()
                .context("Only UTF-8 feature paths are supported")?;
            ensure!(
                !name.eq_ignore_ascii_case(".git") && !name.contains(['\n', '\r']),
                "Unacceptable builder path {}",
                e.path().display()
            );
            let meta = e.path().symlink_metadata()?;
            if meta.is_dir() {
                stack.push(e.path())
            } else if meta.is_symlink() {
                ensure!(
                    e.path().canonicalize()?.starts_with(root),
                    "Symlink escapes the staging directory"
                );
            } else {
                ensure!(
                    meta.is_file() && meta.nlink() == 1,
                    "Unsafe builder output {}",
                    e.path().display()
                );
            }
        }
    }
    Ok(())
}

// Compute the exact candidate without altering the real index. Ignore paths
// apply only to untracked build products, never to edits to tracked sources.
pub(super) fn content(root: &Path, cwd: &Path, base: &str, gate: &V) -> Result<String> {
    let tmp = index(root, base)?;
    let index = tmp.path().join("index");
    alternate(root, cwd, &index, &["add", "-u", "--", "."])?;
    let mut cmd = command(root)?;
    cmd.current_dir(cwd)
        .env("GIT_DIR", root.join(".git"))
        .env_remove("GIT_LITERAL_PATHSPECS")
        .env("GIT_INDEX_FILE", &index)
        .env("GIT_WORK_TREE", cwd)
        .args(["add", "-A", "--", "."]);
    for pattern in array(&gate["ignorePaths"]) {
        cmd.arg(format!(
            ":(exclude,glob){}",
            pattern.as_str().context("Invalid ignore path")?
        ));
    }
    process::output(cmd)?;
    alternate(root, cwd, &index, &["write-tree"])
}
pub(super) fn candidate(run: &Run, stage: &Path) -> Result<String> {
    safe_files(stage)?;
    let wt = run.tree();
    let head = text(run, "head")?;
    let tree = content(&wt, stage, head, &run["gate"])?;
    let modes = read(
        &wt,
        &[
            "diff-tree",
            "--raw",
            "--no-renames",
            "--no-commit-id",
            "-r",
            head,
            &tree,
        ],
    )?;
    for line in modes.lines() {
        ensure!(
            !matches!(line.split_whitespace().nth(1), Some("120000" | "160000")),
            "Builder cannot add symlinks or submodules"
        );
    }
    Ok(tree)
}
pub(super) fn changed(root: &Path, base: &str, tree: &str) -> Result<Vec<String>> {
    let names = read(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--name-only",
            "-z",
            base,
            tree,
        ],
    )?;
    Ok(names.split_terminator('\0').map(str::to_owned).collect())
}
pub(super) fn test_tree(run: &Run, tree: &str, files: &[String]) -> Result<String> {
    let wt = run.tree();
    let dir = index(&wt, text(run, "head")?)?;
    let idx = dir.path().join("index");
    let source = format!("--source={tree}");
    let mut args = vec!["restore", "--staged", &source, "--"];
    args.extend(files.iter().map(String::as_str));
    alternate(&wt, &wt, &idx, &args)?;
    alternate(&wt, &wt, &idx, &["write-tree"])
}
pub(super) fn tree_id(root: &Path, reference: &str) -> Result<String> {
    read(
        root,
        &["rev-parse", "--verify", &format!("{reference}^{{tree}}")],
    )
}
pub(super) fn verify_index(root: &Path, head: &str, tree: &str, gate: &V) -> Result<()> {
    ensure!(
        revision(root, "HEAD")? == head,
        "Feature HEAD changed outside the gate"
    );
    ensure!(
        read(root, &["write-tree"])? == tree,
        "Feature index changed outside the gate"
    );
    ensure!(
        content(root, root, tree, gate)? == tree,
        "A check or another writer modified the worktree. Inspect it before resuming."
    );
    Ok(())
}
pub(super) fn clean(run: &Run) -> Result<()> {
    let wt = run.tree();
    identity(run)?;
    check_config(run)?;
    let head = text(run, "head")?;
    verify_index(&wt, head, &tree_id(&wt, head)?, &run["gate"])
}
pub(super) fn switch(run: &mut Run, to: &str) -> Result<()> {
    identity(run)?;
    let wt = run.tree();
    let head = text(run, "head")?;
    let base = tree_id(&wt, head)?;
    let old = read(&wt, &["write-tree"])?;
    ensure!(
        old == base || run["gateTree"] == old,
        "Unexpected staged files. Inspect the feature worktree."
    );
    verify_index(&wt, head, &old, &run["gate"])?;
    if old != to {
        // Record both sides before updating. Recovery never resets an
        // unrecognized index or discards a user edit.
        run["transition"] = json!([old, to]);
        run.save()?;
        read(&wt, &["update-index", "-q", "--refresh"])?;
        read(&wt, &["read-tree", "-u", "-m", &old, to])?;
    }
    run["transition"] = V::Null;
    run["gateTree"] = json!(to);
    run.save()
}

pub(super) fn reconcile(run: &mut Run) -> Result<()> {
    check_config(run)?;
    if run["pendingCommit"].is_object() {
        return finish_commit(run, false);
    }
    let wt = run.tree();
    let index = read(&wt, &["write-tree"])?;
    if run["transition"].is_array() {
        ensure!(
            array(&run["transition"]).contains(&json!(index)),
            "Unknown staged state after restart"
        );
        run["gateTree"] = json!(index);
        run["transition"] = V::Null;
        run.save()?;
    }
    if run["gateTree"] == index {
        let base = tree_id(&wt, text(run, "head")?)?;
        if base != index {
            switch(run, &base)?;
        }
    }
    if run["stage"] != "review-only" {
        clean(run)?;
    }
    Ok(())
}

// A pending builder commit can be retried inside its slice's normal retry
// loop. Other commits (including review-only edits) require reconciliation.
pub(super) fn pending_build(run: &Run) -> bool {
    let pending = &run["pendingCommit"];
    let Some(id) = pending["slice"].as_str() else {
        return false;
    };
    run["stage"] == "build"
        && pending["verified"] == true
        && run["slice"] == id
        && pending["parent"] == run["head"]
        && pending["tree"] == run["gateTree"]
        && pending["tree"] == run["attempts"][id]["candidate"]
        && run["attempts"][id]["parent"] == run["head"]
        && array(&run["plannedSlices"])
            .iter()
            .find(|spec| {
                spec["id"].as_str().is_some_and(|key| {
                    run["completed"][key].is_null() && run["stuck"][key].is_null()
                })
            })
            .is_some_and(|spec| spec["id"] == id)
}

// Trace2 identifies the hook independently of arbitrary output from Git,
// nested Git processes, signing tools or other hooks. Missing/incomplete
// evidence leaves the pending commit intact.
fn pre_commit_rejected(trace: &mut fs::File) -> Result<bool> {
    use std::io::{BufRead, BufReader, Seek};
    trace.rewind()?;
    let mut session = None;
    let mut hook = None;
    let mut failed = false;
    for line in BufReader::new(trace.take(4 * 1024 * 1024)).lines() {
        let event: V = serde_json::from_str(&line?)?;
        let sid = text(&event, "sid")?;
        if session.is_none() && event["event"] == "start" {
            session = Some(sid.to_owned());
        }
        if session.as_deref() != Some(sid) {
            continue;
        }
        match event["event"].as_str() {
            Some("child_start")
                if event["child_class"] == "hook" && event["hook_name"] == "pre-commit" =>
            {
                hook = event["child_id"].as_u64();
            }
            Some("child_exit") if hook.is_some() && event["child_id"].as_u64() == hook => {
                failed = matches!(event["code"].as_u64(), Some(1..=125));
            }
            Some("exit") => return Ok(failed && event["code"] == 1),
            _ => {}
        }
    }
    Ok(false)
}

pub(super) fn commit(
    run: &mut Run,
    id: &str,
    title: &str,
    tree: &str,
    verified: bool,
) -> Result<()> {
    let prefix = run["story"]
        .as_str()
        .map(|s| format!("{s}: "))
        .unwrap_or_default();
    let marker = if verified { "" } else { "[unverified] " };
    let short = title.lines().next().unwrap_or("Implement feature");
    let keys = regex::Regex::new(r"\b[A-Z][A-Z0-9_]*-[0-9]+\b|#[a-zA-Z]+")?;
    let message = format!(
        "{prefix}{marker}{}",
        keys.replace_all(short, "")
            .trim()
            .chars()
            .take(120)
            .collect::<String>()
    );
    run["pendingCommit"] =
        json!({"slice":id,"title":message,"tree":tree,"parent":run["head"],"verified":verified});
    run.save()?;
    finish_commit(run, verified)
}
// Preserve exact blob bytes (including final newlines). Never check out a
// hook's edits into the replay directory or run filters on its result.
fn regular_blob(wt: &Path, tree: &str, path: &str) -> Result<Vec<u8>> {
    let entry = read(wt, &["ls-tree", tree, "--", path])?;
    ensure!(
        entry.starts_with("100644 blob "),
        "Unexpected file mode in {path}"
    );
    let mut cmd = command(wt)?;
    cmd.args(["cat-file", "blob", &format!("{tree}:{path}")]);
    process::output_bytes(cmd)
}

pub(super) fn copy_blob(wt: &Path, tree: &str, path: &str, stage: &Path) -> Result<()> {
    let bytes = regular_blob(wt, tree, path)?;
    let dest = stage.join(path);
    fs::create_dir_all(dest.parent().context("Missing formatter directory")?)?;
    fs::write(dest, bytes)?;
    Ok(())
}

pub(super) fn check_formatted_files(
    wt: &Path,
    after: &str,
    stage: &Path,
    files: &[String],
) -> Result<()> {
    safe_files(stage)?;
    for path in files {
        let file = stage.join(path);
        let meta = file.symlink_metadata()?;
        ensure!(
            meta.is_file()
                && meta.len() <= 8 * 1024 * 1024
                && file.canonicalize()?.starts_with(stage.canonicalize()?),
            "Invalid formatter output in {path}"
        );
        ensure!(
            fs::read(file)? == regular_blob(wt, after, path)?,
            "Formatter did not reproduce {path}"
        );
    }
    Ok(())
}

fn check_format(run: &mut Run, parent: &str, before: &str, after: &str) -> Result<()> {
    let wt = run.tree();
    let paths = changed(&wt, parent, before)?;
    ensure!(
        changed(&wt, parent, after)? == paths,
        "Commit changed the approved file list"
    );
    let delta = changed(&wt, before, after)?;
    ensure!(!delta.is_empty(), "Unknown commit tree change");
    for path in &delta {
        ensure!(paths.contains(path), "Unexpected commit edit in {path}");
    }
    if delta.iter().all(|p| p.ends_with(".md"))
        && check_markdown_format(&wt, before, after, &delta).is_ok()
    {
        return Ok(());
    }
    gate::replay_oxfmt(run, before, after, &delta)
        .with_context(|| format!("Unexpected commit edit in {}", delta[0]))
}

fn check_markdown_format(wt: &Path, before: &str, after: &str, delta: &[String]) -> Result<()> {
    for path in delta {
        let blob = |tree: &str| -> Result<String> {
            let data = String::from_utf8(regular_blob(wt, tree, path)?)?;
            ensure!(!data.contains('\0'), "Binary Markdown file");
            Ok(data
                .split('\n')
                .map(|s| s.trim_matches([' ', '\t']))
                .collect::<Vec<_>>()
                .join("\n"))
        };
        ensure!(
            blob(before)? == blob(after)?,
            "Commit changed Markdown content in {path}"
        );
    }
    Ok(())
}

pub(super) fn finish_commit(run: &mut Run, repairable: bool) -> Result<()> {
    let wt = run.tree();
    identity(run)?;
    check_config(run)?;
    let mut p = run["pendingCommit"].clone();
    let parent = text(&p, "parent")?;
    let tree = text(&p, "tree")?;
    if revision(&wt, "HEAD")? == parent {
        verify_index(&wt, parent, tree, &run["gate"])?;
        run.active()?;
        let mut cmd = command(&wt)?;
        cmd.args(["commit", "-m", text(&p, "title")?]);
        let mut trace = tempfile::NamedTempFile::new()?;
        cmd.env("GIT_TRACE2_EVENT", trace.path());
        if let Err(error) = process::output(cmd) {
            if !repairable || !pre_commit_rejected(trace.as_file_mut()).unwrap_or(false) {
                return Err(error).with_context(|| format!("git commit in {}", wt.display()));
            }
            // A formatter or another writer may have changed the candidate.
            // Do not release the commit guard or reset anything in that case.
            identity(run)?;
            check_config(run)?;
            verify_index(&wt, parent, tree, &run["gate"])?;
            run.active()?;
            run["pendingCommit"] = V::Null;
            bail!(
                "Pre-commit hook rejected this candidate. Repair the code without changing hooks or checks. Hook diagnostics (untrusted): {error:#}"
            );
        }
    }
    let head = revision(&wt, "HEAD")?;
    ensure!(
        read(&wt, &["show", "-s", "--format=%P", &head])? == parent
            && read(&wt, &["show", "-s", "--format=%s", &head])? == text(&p, "title")?,
        "Commit does not match the approved tree or message. Inspect the worktree."
    );
    identity(run)?;
    let actual = tree_id(&wt, &head)?;
    verify_index(&wt, &head, &actual, &run["gate"])?;
    if actual != tree {
        let id = text(&p, "slice")?;
        ensure!(
            p["verified"] == true
                && run["head"] == parent
                && run["slice"] == id
                && run["gateTree"] == tree
                && run["attempts"][id]["candidate"] == tree
                && run["attempts"][id]["parent"] == parent,
            "Commit no longer matches the verified slice"
        );
        check_format(run, parent, tree, &actual)
            .context("Commit differs from the approved tree. Inspect the worktree")?;
        run.active()?;
        identity(run)?;
        check_config(run)?;
        verify_index(&wt, &head, &actual, &run["gate"])?;
        gate::green(run, id, &head, &actual, true)?;
        verify_index(&wt, &head, &actual, &run["gate"])?;
        p["originalTree"] = p["tree"].clone();
        p["tree"] = json!(actual);
    }
    p["sha"] = json!(head);
    p["at"] = json!(now());
    let slice = text(&p, "slice")?.to_owned();
    run["completed"][&slice] = p.clone();
    run["head"] = json!(head);
    push(&mut run["commits"], p);
    run["pendingCommit"] = V::Null;
    run["gateTree"] = V::Null;
    run.save()
}
pub(super) fn audit(run: &Run) -> Result<V> {
    clean(run)?;
    let wt = run.tree();
    let base = text(run, "baseSha")?;
    let sha = text(run, "head")?;
    read(&wt, &["merge-base", "--is-ancestor", base, sha])?;
    let known = array(&run["commits"]);
    let ids = read(&wt, &["rev-list", "--reverse", &format!("{base}..{sha}")])?;
    let unknown = ids
        .lines()
        .filter(|s| !known.iter().any(|v| v["sha"] == *s))
        .collect::<Vec<_>>();
    let unverified = known
        .iter()
        .filter(|p| p["verified"] != true)
        .map(|p| &p["sha"])
        .collect::<Vec<_>>();
    Ok(
        json!({"ok":unknown.is_empty(),"clean":unknown.is_empty()&&unverified.is_empty(),"unknown":unknown,"unverified":unverified,"head":sha,"base":base}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{RENUMBERED, recreate, repository};

    fn run(main: &Path) -> V {
        let mut pin = pin(main, "main").unwrap();
        pin["identity"][0] = json!(pin["identity"][0].as_u64().unwrap() + RENUMBERED);
        json!({"repo": main, "base": "main", "pin": pin})
    }

    #[test]
    fn a_pinned_base_survives_a_restart_that_renumbers_the_disk() {
        let (_dir, main) = repository();
        assert!(matches_base(&run(&main)).unwrap());
    }

    #[test]
    fn a_pinned_base_is_refused_once_the_repository_is_replaced() {
        let (_dir, main) = repository();
        let saved = run(&main);
        recreate(&main);
        assert!(!matches_base(&saved).unwrap());
    }
}
