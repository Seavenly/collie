//! Quarantine a worktree before removal so late writes at its original
//! path are never swept up by Git. Nobody recursively deletes the slot.
use super::{
    checkout::{Checkout, administrative},
    inventory::Usage,
    process::{self, Tree},
    wait,
};
use crate::{git, provider, review::registry};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    path::Path,
    time::{Duration, Instant},
};

fn unused(root: &Path, confirmed: bool, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        let (active, complete) = process::users(root, &Tree::default())?;
        ensure!(
            complete || confirmed,
            "The worktree may still be in use. Git kept it."
        );
        if active == 0 {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "The worktree is still in use.");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn unreferenced(paths: &[&Path]) -> Result<()> {
    ensure!(
        !wait(registry::active())?
            .iter()
            .any(|entry| paths.contains(&entry.root.as_path())),
        "A local tuicr review still refers to this worktree. Git kept it."
    );
    Ok(())
}

pub(super) fn remove(
    checkout: &Checkout,
    stamp: Option<&str>,
    confirmed: bool,
    lease: &File,
    report: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let main = checkout.main.as_deref().context("Missing main checkout.")?;
    let root = &checkout.root;
    wait(checkout.unchanged(
        stamp,
        "The worktree changed after the preview. Git kept it.",
    ))?;
    unreferenced(&[root])?;
    wait(Usage::require_unused(&[root], confirmed))?;
    unused(root, confirmed, Duration::from_secs(3))?;
    let slot = tempfile::Builder::new()
        .prefix(".collie-cleanup-")
        .tempdir_in(root.parent().context("Invalid checkout folder.")?)?
        .keep();
    let parked = slot.join("checkout");
    let git = |verb: &str, paths: &[&Path]| -> Result<()> {
        let mut command = git::command(main)?;
        command
            .args(["--no-replace-objects", "worktree", verb, "--"])
            .args(paths);
        provider::inherit(&mut command, lease)?;
        wait(provider::output(command, 16384, 6, false))?;
        Ok(())
    };
    let attempt = || -> Result<()> {
        report(&parked)?;
        ensure!(
            stamp.is_none_or(|s| git::same_stamp(Some(s), checkout.stamp().as_deref())),
            "The recorded worktree identity changed before it could move."
        );
        ensure!(
            administrative(&checkout.admin)?.is_empty(),
            "The worktree's Git state changed before the move."
        );
        git("move", &[root, &parked])?;
        wait(Usage::require_unused(&[root, &parked], confirmed))?;
        unreferenced(&[root, &parked])?;
        let mut expected = checkout.clone();
        expected.root = parked.clone();
        wait(expected.unchanged(None, "The worktree changed while it was closing."))?;
        unused(&parked, confirmed, Duration::ZERO)?;
        ensure!(
            administrative(&checkout.admin)?.is_empty(),
            "The worktree's Git state changed before removal."
        );
        git("remove", &[&parked])
    };
    let result = attempt().map_err(|e| {
        if parked.try_exists().unwrap_or(true)
            && (root.try_exists().unwrap_or(true) || git("move", &[&parked, root]).is_err())
        {
            anyhow::anyhow!(
                "{e} Check the worktree in its holding folder at {}.",
                parked.display()
            )
        } else {
            anyhow::anyhow!("{e} Check the worktree at {}.", root.display())
        }
    });
    let _ = fs::remove_dir(slot);
    result
}
