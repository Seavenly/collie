//! Use approved commands for baseline, slices, final tree and Epic candidates.
//! Recovery may also reproduce a pinned formatter in a disposable directory.
use super::*;
use regex::Regex;

const OXFMT: &str = "oxfmt --no-error-on-unmatched-pattern -- {files}";

// Read the pinned configuration as data. Never execute repository scripts
// during preview, infer a package download, or replace an explicit choice.
pub(super) fn suggest_formatter(repo: &Path, base: &str, gate: &mut V) -> Result<()> {
    if !gate["normalizeCmds"].is_null() {
        return Ok(());
    }
    let names = git::read(
        repo,
        &[
            "ls-tree",
            "--name-only",
            base,
            "--",
            ".oxfmtrc.json",
            "lint-staged.config.mjs",
        ],
    )?;
    if names.lines().count() == 2
        && git::read(repo, &["show", &format!("{base}:lint-staged.config.mjs")])?
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| word == "oxfmt")
    {
        gate["normalizeCmds"] = json!([OXFMT]);
    }
    Ok(())
}

pub(super) fn commands(v: &V) -> Result<Vec<String>> {
    let values = match v {
        V::Null => vec![],
        V::String(s) if s.trim().is_empty() => vec![],
        V::String(_) => vec![v],
        V::Array(items) => items.iter().collect(),
        _ => bail!("Expected a verification command or list"),
    };
    ensure!(values.len() <= 32, "Too many commands");
    values
        .iter()
        .map(|v| {
            let s = v.as_str().context("Check commands must be text")?;
            ensure!(
                !s.trim().is_empty() && !s.contains('\0') && s.len() <= 4096,
                "Invalid check command"
            );
            Ok(s.to_owned())
        })
        .collect()
}
fn infer(repo: &Path) -> Option<&'static str> {
    if repo.join("Cargo.toml").is_file() {
        Some(if repo.join("Cargo.lock").is_file() {
            "cargo test --locked --workspace"
        } else {
            "cargo test --workspace"
        })
    } else if repo.join("go.mod").is_file() {
        Some("go test ./...")
    } else if repo.join("pytest.ini").is_file() {
        Some("python3 -m pytest")
    } else if repo.join("package.json").is_file() {
        let json = fs::read_to_string(repo.join("package.json")).ok()?;
        let package: V = serde_json::from_str(&json).ok()?;
        if !package["scripts"]["test"].is_string() {
            return None;
        }
        Some(if repo.join("pnpm-lock.yaml").is_file() {
            "pnpm test"
        } else if repo.join("yarn.lock").is_file() {
            "yarn test"
        } else {
            "npm test"
        })
    } else {
        None
    }
}
pub(super) fn config(q: &V) -> Result<V> {
    let mut gate = q["gate"].clone();
    if gate.is_null() {
        gate = json!({})
    }
    let allowed = [
        "install",
        "staticCmds",
        "suiteCmd",
        "verifyCmds",
        "normalizeCmds",
        "focusedTestCmd",
        "focusedTestCmds",
        "ignorePaths",
        "timeoutSec",
        "testPathPatterns",
    ];
    for key in gate.as_object().context("Invalid feature gate")?.keys() {
        ensure!(
            allowed.contains(&key.as_str()),
            "Unknown feature gate field {key}"
        );
    }
    let mut verify = commands(&gate["verifyCmds"])?;
    verify.extend(commands(&q["verify"])?);
    gate["verifyCmds"] = json!(verify);
    if gate["install"].is_null() {
        gate["install"] = q["install"].clone()
    }
    if commands(&gate["suiteCmd"])?.is_empty() && verify.is_empty() {
        let repo = Path::new(text(q, "repo")?);
        gate["suiteCmd"] = json!(
            infer(repo)
                .context("No test runner detected. Supply an approved verification command.")?
        );
    }
    for name in [
        "staticCmds",
        "install",
        "normalizeCmds",
        "ignorePaths",
        "testPathPatterns",
    ] {
        if !gate[name].is_null() {
            gate[name] = json!(commands(&gate[name])?)
        }
    }
    for cmd in commands(&gate["normalizeCmds"])? {
        ensure!(
            cmd.contains("{files}"),
            "Scope each formatter with {{files}}"
        );
    }
    for name in ["suiteCmd", "install", "staticCmds", "verifyCmds"] {
        for cmd in commands(&gate[name])? {
            ensure!(
                !cmd.contains("{files}"),
                "Only formatters and focused tests accept {{files}}"
            );
        }
    }
    for name in ["ignorePaths", "testPathPatterns"] {
        for pattern in commands(&gate[name])? {
            relative(&pattern)?;
        }
    }
    if !gate["focusedTestCmd"].is_null() {
        text(&gate, "focusedTestCmd")?;
    }
    if !gate["focusedTestCmds"].is_null() {
        for spec in gate["focusedTestCmds"]
            .as_array()
            .context("Expected per-package commands")?
        {
            text(spec, "cmd")?;
            relative(text(spec, "paths")?)?;
            if let Some(cwd) = spec["cwd"].as_str().filter(|s| *s != ".") {
                relative(cwd)?;
            }
        }
    }
    if gate["timeoutSec"].is_null() {
        gate["timeoutSec"] = json!(900)
    }
    ensure!(
        gate["timeoutSec"]
            .as_u64()
            .is_some_and(|s| (1..=3600).contains(&s)),
        "Set check timeout between 1 and 3600 seconds"
    );
    Ok(gate)
}

fn relative(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && Path::new(name)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            && !name.starts_with('-')
            && !name.contains(['\0', '\n']),
        "Use a safe repository relative path"
    );
    Ok(())
}
fn matches(pattern: &str, path: &str) -> bool {
    let s = regex::escape(pattern)
        .replace(r"\*\*/", "(?:.*/)?")
        .replace(r"\*\*", ".*")
        .replace(r"\*", "[^/]*")
        .replace(r"\?", "[^/]");
    Regex::new(&format!("^{s}$")).is_ok_and(|r| r.is_match(path))
}
fn expand(cmd: &str, files: &[String]) -> Result<String> {
    if !cmd.contains("{files}") {
        return Ok(cmd.to_owned());
    }
    ensure!(!files.is_empty(), "No matching files for command");
    let mut parts = cmd.split("{files}");
    let left = parts.next().unwrap_or_default();
    let right = parts.next().unwrap_or_default();
    ensure!(
        parts.next().is_none()
            && left.ends_with(char::is_whitespace)
            && (right.is_empty() || right.starts_with(char::is_whitespace))
            && !left.contains(['\'', '"', '`', '\\']),
        "Use {{files}} as one unquoted command argument"
    );
    let paths = files
        .iter()
        .map(|s| {
            relative(s)?;
            Ok(format!("'{}'", s.replace('\'', "'\"'\"'")))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(format!("{left}{}{right}", paths.join(" ")))
}
fn checks(gate: &V, verify: bool) -> Result<Vec<String>> {
    let mut result = Vec::new();
    for name in ["staticCmds", "suiteCmd", "verifyCmds"] {
        if !verify && name == "verifyCmds" && !commands(&gate["suiteCmd"])?.is_empty() {
            continue;
        }
        for cmd in commands(&gate[name])? {
            if !result.contains(&cmd) {
                result.push(cmd)
            }
        }
    }
    ensure!(!result.is_empty(), "No approved checks");
    Ok(result)
}

fn result(out: &V) -> Result<()> {
    let tail = out["tail"].as_str().unwrap_or_default();
    let command = text(out, "command")?;
    ensure!(
        out["timedOut"] != true,
        "Check timed out: {command}\n{tail}"
    );
    ensure!(out["exit"] == 0, "Check failed: {command}\n{tail}");
    Ok(())
}
// The state root is shared by all Feature workers, including Epic children.
// Wait outside the command timeout, without blocking cancellation or drain.
fn slot(root: &Path, run: Option<&Run>) -> Result<fs::File> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("verification.lock"))?;
    loop {
        if let Some(run) = run {
            run.active()?;
            if shutdown::draining() {
                return Err(shutdown::Paused.into());
            }
        } else {
            ensure!(
                !root.join("workflows.disabled").exists(),
                "Trails is disabled"
            );
        }
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(200)),
            Err(fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

fn record(run: &mut Run, label: &str, tree: &str, cwd: &Path, cmd: &str) -> Result<V> {
    begin(run, label)?;
    let _slot = slot(&run.root, Some(run))?;
    let item = process::check(
        Some(run),
        cwd,
        cmd,
        run["gate"]["timeoutSec"].as_u64().unwrap_or(900),
    )?;
    finish(run, label, tree, item)
}

fn begin(run: &mut Run, label: &str) -> Result<()> {
    run["checking"] = json!(label);
    run.checkpoint(&format!("Check {label}"))
}

fn finish(run: &mut Run, label: &str, tree: &str, mut item: V) -> Result<V> {
    run["checking"] = V::Null;
    item["label"] = json!(label);
    item["tree"] = json!(tree);
    item["at"] = json!(now());
    item["slice"] = run["slice"].clone();
    item["head"] = if run["pendingCommit"].is_object() {
        json!(git::revision(&run.tree(), "HEAD")?)
    } else {
        run["head"].clone()
    };
    if item["reusedFrom"].is_number() {
        increment(&mut run["runStats"]["gateReuses"]);
    } else {
        increment(&mut run["runStats"]["gateRuns"]);
    }
    push(&mut run["ledger"], item.clone());
    run.save()?;
    Ok(item)
}
// Only a real, successful execution followed by an integrity check can
// supply proof. Never chain reuse records or look past a newer failure.
fn proof(ledger: &[V], key: &str) -> Option<usize> {
    let i = ledger
        .iter()
        .rposition(|v| v["checkKey"] == key && v["reusedFrom"].is_null())?;
    let entry = &ledger[i];
    (entry["validated"] == true && entry["exit"] == 0 && entry["timedOut"] == false).then_some(i)
}

fn suite(run: &mut Run, label: &str, head: &str, tree: &str, cmd: &str) -> Result<()> {
    let wt = run.tree();
    let external = commands(&run["gate"]["verifyCmds"])?
        .iter()
        .any(|s| s == cmd);
    let key = hash(&json!([tree, cmd, run["gate"], run["reviewCycle"]]));
    let validate = |run: &Run| -> Result<()> {
        git::identity(run)?;
        git::check_config(run)?;
        git::verify_index(&wt, head, tree, &run["gate"])
    };
    if !external
        && label != "baseline"
        // A landed hook edit requires fresh verification, even on a later Resume.
        && run["pendingCommit"].is_null()
        && let Some(i) = proof(array(&run["ledger"]), &key)
    {
        begin(run, label)?;
        run.active()?;
        validate(run)?;
        finish(
            run,
            label,
            tree,
            json!({"command":cmd,"exit":0,"timedOut":false,"durationMs":0,
            "checkKey":key,"reusedFrom":i}),
        )?;
        return Ok(());
    }
    for attempt in 0..=1 {
        begin(run, label)?;
        let _slot = slot(&run.root, Some(run))?;
        validate(run)?;
        let mut item = process::check(
            Some(run),
            &wt,
            cmd,
            run["gate"]["timeoutSec"].as_u64().unwrap_or(900),
        )?;
        let checked = validate(run);
        if !external {
            item["checkKey"] = json!(key);
            item["validated"] = json!(checked.is_ok());
        }
        if attempt == 1 {
            item["retryOf"] = json!(array(&run["ledger"]).len() - 1);
        }
        let item = finish(run, label, tree, item)?;
        checked?;
        if external || item["transient"].is_null() {
            return result(&item);
        }
        if attempt == 1 {
            // Preserve the candidate. A new builder is unlikely to resolve
            // repeated resource failures on an identical tree.
            if label == "slice" && run["pendingCommit"].is_null() {
                run["recheck"] = run["slice"].clone();
            }
            return result(&item).context("Verification failed twice with a possible timing or environment issue. Inspect the check before resuming.");
        }
    }
    unreachable!()
}

pub(super) fn baseline(run: &mut Run) -> Result<()> {
    git::clean(run)?;
    let wt = run.tree();
    let tree = git::tree_id(&wt, "HEAD")?;
    for (i, cmd) in commands(&run["gate"]["install"])?.iter().enumerate() {
        if run["installed"][&i.to_string()] == true {
            continue;
        }
        let r = record(run, "install", &tree, &wt, cmd)?;
        git::clean(run).context("Install changed the feature checkout")?;
        result(&r)?;
        run["installed"][i.to_string()] = json!(true);
        run.save()?;
    }
    for command in checks(&run["gate"], true)? {
        let head = text(run, "head")?.to_owned();
        suite(run, "baseline", &head, &tree, &command).context(super::BASELINE_FAILURE)?;
    }
    Ok(())
}

pub(super) fn candidate(root: &Path, q: &V, wt: &Path) -> Result<()> {
    let gate = config(q)?;
    let head = git::revision(wt, "HEAD")?;
    let tree = git::tree_id(wt, &head)?;
    let timeout = gate["timeoutSec"].as_u64().unwrap_or(900);
    git::verify_index(wt, &head, &tree, &gate)?;
    for cmd in commands(&gate["install"])?
        .into_iter()
        .chain(checks(&gate, true)?)
    {
        let _slot = slot(root, None)?;
        git::verify_index(wt, &head, &tree, &gate)?;
        let r = process::check(None, wt, &cmd, timeout)?;
        git::verify_index(wt, &head, &tree, &gate)?;
        result(&r)?;
    }
    Ok(())
}

fn formatter_command(wt: &Path, template: &str, files: &[String]) -> Result<String> {
    let mut cmd = expand(template, files)?;
    if template == OXFMT {
        // The exported candidate intentionally has no node_modules.
        // Resolve only the installation in the controller's worktree.
        let bin = wt.join("node_modules/.bin/oxfmt");
        ensure!(
            bin.is_file(),
            "Missing worktree oxfmt. Check the approved dependency install."
        );
        cmd = cmd.replacen(
            "oxfmt",
            &format!("'{}'", bin.display().to_string().replace('\'', "'\\''")),
            1,
        );
    }
    Ok(cmd)
}

// Reproduce only the built-in formatter. A legacy approval with no formatter
// can recover an already landed hook on Resume, never infer a new build step.
pub(super) fn replay_oxfmt(
    run: &mut Run,
    before: &str,
    after: &str,
    files: &[String],
    landed: bool,
) -> Result<()> {
    let configured = &run["gate"]["normalizeCmds"];
    ensure!(
        configured == &json!([OXFMT])
            || (landed && configured.is_null() && run["parent"].is_null()),
        "No eligible oxfmt recovery for this gate"
    );
    let wt = run.tree();
    let base = text(run, "baseSha")?;
    let mut pinned = json!({});
    suggest_formatter(&wt, base, &mut pinned)?;
    ensure!(
        pinned["normalizeCmds"] == json!([OXFMT]),
        "No pinned oxfmt rule"
    );
    let config = |tree: &str| {
        git::read(
            &wt,
            &[
                "ls-tree",
                tree,
                "--",
                ".oxfmtrc.json",
                "lint-staged.config.mjs",
            ],
        )
    };
    let original = config(base)?;
    ensure!(
        original.lines().all(|s| s.starts_with("100644 blob "))
            && original == config(before)?
            && original == config(after)?,
        "Formatter configuration changed"
    );
    let bin = wt.join("node_modules/.bin/oxfmt").canonicalize()?;
    ensure!(
        bin.starts_with(wt.join("node_modules")) && bin.is_file(),
        "Expected the worktree oxfmt installation"
    );
    let dir = tempfile::tempdir()?;
    let stage = dir.path();
    git::copy_blob(&wt, before, ".oxfmtrc.json", stage)?;
    for file in files {
        relative(file)?;
        git::copy_blob(&wt, before, file, stage)?;
    }
    let cmd = formatter_command(&wt, OXFMT, files)?;
    let item = record(run, "reproduce formatting", before, stage, &cmd)?;
    result(&item)?;
    git::check_formatted_files(&wt, after, stage, files)
}

pub(super) fn normalized(run: &mut Run, stage: &Path) -> Result<String> {
    let wt = run.tree();
    let head = text(run, "head")?.to_owned();
    let mut tree = git::candidate(run, stage)?;
    let changed = git::changed(&wt, &head, &tree)?;
    let files = changed
        .iter()
        .filter(|s| stage.join(s).is_file())
        .cloned()
        .collect::<Vec<_>>();
    if !files.is_empty() {
        for template in commands(&run["gate"]["normalizeCmds"])? {
            let cmd = formatter_command(&wt, &template, &files)?;
            let r = record(run, "normalize", &tree, stage, &cmd)?;
            result(&r)?;
            tree = git::candidate(run, stage)?;
        }
        ensure!(
            git::changed(&wt, &head, &tree)?
                .iter()
                .all(|s| changed.contains(s)),
            "Formatter modified unrelated files"
        );
    }
    Ok(tree)
}
struct Focus {
    commands: Vec<(String, String)>,
    unrunnable: Vec<String>,
}
fn focus(gate: &V, tests: &[String]) -> Result<Focus> {
    let mut cmds = Vec::new();
    let mut left = tests.to_vec();
    for spec in array(&gate["focusedTestCmds"]) {
        let pattern = text(spec, "paths")?;
        let cwd = spec["cwd"].as_str().unwrap_or(".");
        let mut files = Vec::new();
        for file in &left {
            if matches(pattern, file) {
                let path = if cwd == "." {
                    file
                } else {
                    file.strip_prefix(&format!("{cwd}/"))
                        .context("Test path does not match package cwd")?
                };
                files.push(path.to_owned())
            }
        }
        left.retain(|path| !matches(pattern, path));
        if !files.is_empty() {
            cmds.push((cwd.to_owned(), expand(text(spec, "cmd")?, &files)?))
        }
    }
    if !left.is_empty()
        && let Some(template) = gate["focusedTestCmd"].as_str()
    {
        cmds.push((".".into(), expand(template, &left)?));
        left.clear();
    }
    Ok(Focus {
        commands: cmds,
        unrunnable: left,
    })
}

// Run just the new tests against the original implementation. This evidence
// comes from the host, even when the builder reports a green solution.
fn red(run: &mut Run, spec: &V, tree: &str, handoff: &V) -> Result<()> {
    let wt = run.tree();
    let head = text(run, "head")?.to_owned();
    let id = text(spec, "id")?;
    let files = git::changed(&wt, &head, tree)?;
    let mut patterns = commands(&run["gate"]["testPathPatterns"])?;
    if patterns.is_empty() {
        patterns = [
            "**/tests/**",
            "**/test/**",
            "**/*_test.*",
            "**/test_*",
            "**/*.test.*",
            "**/*.spec.*",
            "**/*Test.*",
            "**/tests.*",
            "**/__tests__/**",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
    }
    let mut tests = commands(&handoff["testPaths"])?;
    for path in &tests {
        relative(path)?;
        ensure!(
            files.contains(path),
            "Reported test was not changed: {path}"
        );
    }
    for path in files
        .iter()
        .filter(|s| patterns.iter().any(|p| matches(p, s)))
    {
        if !tests.contains(path) {
            tests.push(path.clone())
        }
    }
    let mut warnings = vec![];
    let focus_only =
        Regex::new(r"\b(it|test|describe|context)\.only\s*\(|\b(fit|fdescribe|ftest)\s*\(")?;
    let skipped = Regex::new(
        r"(it|test|describe|context)\.(skip|todo)\(|@pytest\.mark\.skip|#\[ignore|t\.Skip\(",
    )?;
    let assertion = Regex::new(r"\b(assert\w*|expect|should|toBe|toEqual|toThrow)\b")?;
    for path in &tests {
        let diff = git::read(
            &wt,
            &["diff", "--no-ext-diff", "-U0", &head, tree, "--", path],
        )?;
        for line in diff.lines() {
            if line.starts_with('+') && !line.starts_with("+++") {
                ensure!(!focus_only.is_match(line), "Focused-only test in {path}");
                if skipped.is_match(line) {
                    warnings.push(format!("Skipped test in {path}"));
                }
            } else if line.starts_with('-') && assertion.is_match(line) {
                warnings.push(format!("Removed assertion in {path}"));
            }
        }
    }
    warnings.sort();
    warnings.dedup();
    run["testEdits"][id] = json!(warnings);
    if spec["verificationMode"] == "verify" {
        ensure!(
            !commands(&run["gate"]["verifyCmds"])?.is_empty(),
            "Verify mode needs approved verification commands"
        );
        return Ok(());
    }
    let exemption = handoff["requestRedExempt"]
        .as_str()
        .filter(|s| !s.trim().is_empty());
    if spec["redExempt"] == true || exemption.is_some() {
        run["red"][id] = json!({"outcome":"exempt","reason":exemption.unwrap_or("Plan exception"),"tests":tests});
        return Ok(());
    }
    ensure!(
        !tests.is_empty(),
        "Test slice needs changed test paths or a reason for exemption"
    );
    let Focus {
        commands: paths,
        unrunnable,
    } = focus(&run["gate"], &tests)?;
    let red = git::test_tree(run, tree, &tests)?;
    if run["red"][id]["tree"] == red
        && run["red"][id]["commands"] == json!(paths)
        && run["red"][id]["unrunnable"] == json!(unrunnable)
    {
        return Ok(());
    }
    if !paths.is_empty() {
        git::switch(run, &red)?;
    }
    for (cwd, cmd) in &paths {
        let package = wt.join(cwd).canonicalize()?;
        ensure!(
            package.starts_with(&wt),
            "Focused test escapes the worktree"
        );
        let r = record(run, "red", &red, &package, cmd)?;
        git::verify_index(&wt, &head, &red, &run["gate"])?;
        if r["exit"] != 0 && !r["exit"].as_i64().is_some_and(|v| (1..126).contains(&v)) {
            result(&r).context("Focused runner failed before producing test evidence")?;
        }
        ensure!(
            r["exit"] != 0,
            "Focused test must fail before implementation. Use an explicit exemption if it should already pass."
        );
    }
    let outcome = if unrunnable.is_empty() {
        "failed"
    } else {
        "unchecked"
    };
    run["red"][id] = json!({"outcome":outcome,"tree":red,"tests":tests,"commands":paths,"unrunnable":unrunnable});
    run.save()
}

pub(super) fn check_slice(run: &mut Run, spec: &V, tree: &str, handoff: &V) -> Result<()> {
    let head = text(run, "head")?.to_owned();
    let id = text(spec, "id")?;
    git::clean(run)?;
    red(run, spec, tree, handoff)?;
    git::switch(run, tree)?;
    green(run, id, &head, tree, spec["verificationMode"] == "verify")
}

// The focused tests and suite must pass on the exact index we will accept.
// A landed commit can be checked in place without moving HEAD back.
pub(super) fn green(run: &mut Run, id: &str, head: &str, tree: &str, verify: bool) -> Result<()> {
    let wt = run.tree();
    for entry in array(&run["red"][id]["commands"]).to_vec() {
        let cwd = wt
            .join(entry[0].as_str().context("Missing package")?)
            .canonicalize()?;
        ensure!(cwd.starts_with(&wt), "Package escapes worktree");
        let r = record(
            run,
            "green",
            tree,
            &cwd,
            entry[1].as_str().context("Missing focused test")?,
        )?;
        git::verify_index(&wt, &head, tree, &run["gate"])?;
        result(&r)?;
    }
    for cmd in checks(&run["gate"], verify)? {
        suite(run, "slice", head, tree, &cmd)?;
    }
    git::identity(run)?;
    git::check_config(run)?;
    Ok(())
}

pub(super) fn final_checks(run: &mut Run) -> Result<()> {
    git::clean(run)?;
    let wt = run.tree();
    let tree = git::tree_id(&wt, "HEAD")?;
    for cmd in checks(&run["gate"], true)? {
        let head = text(run, "head")?.to_owned();
        suite(run, "final", &head, &tree, &cmd)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_latest_validated_execution_is_reusable() {
        let pass = json!({"checkKey":"one","validated":true,"exit":0,"timedOut":false});
        let reused = json!({"checkKey":"one","reusedFrom":0,"exit":0,"timedOut":false});
        assert_eq!(proof(&[pass.clone(), reused], "one"), Some(0));
        assert_eq!(proof(std::slice::from_ref(&pass), "two"), None);
        for invalid in [
            json!({"exit":0}),
            json!({"checkKey":"one","exit":0,"validated":false}),
            json!({"checkKey":"one","validated":true,"exit":1,"timedOut":false}),
            json!({"checkKey":"one","validated":true,"exit":0,"timedOut":true}),
        ] {
            assert_eq!(proof(std::slice::from_ref(&invalid), "one"), None);
            if invalid["checkKey"] == "one" {
                assert_eq!(proof(&[pass.clone(), invalid], "one"), None);
            }
        }
    }

    #[test]
    fn package_tests_resolve_in_their_own_directory() -> Result<()> {
        let g = config(
            &json!({"verify":"true","gate":{"focusedTestCmds":[{"paths":"app/**","cwd":"app","cmd":"npm test {files}"}],"focusedTestCmd":"pytest {files}"}}),
        )?;
        let actual = focus(&g, &["app/a.test.ts".into(), "server/test_one.py".into()])?;
        assert_eq!(
            actual.commands,
            vec![
                ("app".into(), "npm test 'a.test.ts'".into()),
                (".".into(), "pytest 'server/test_one.py'".into())
            ]
        );
        assert!(actual.unrunnable.is_empty());
        assert!(matches("**/tests/**", "tests/example.rs"));
        assert!(matches("**/*_test.*", "foo_test.go"));
        Ok(())
    }
    #[test]
    fn gate_rejects_unscoped_normalizers_and_path_escapes() {
        assert!(config(&json!({"verify":"true","gate":{"normalizeCmds":["format-all"]}})).is_err());
        assert!(expand("run {files}", &["../other".into()]).is_err());
        assert!(expand("run \"{files}\"", &["x".into()]).is_err());
        assert_eq!(
            expand("run {files}", &["it's".into()]).unwrap(),
            "run 'it'\"'\"'s'"
        );
    }
}
