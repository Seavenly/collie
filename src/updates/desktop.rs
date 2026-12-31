use super::catalog::{Release, http};
use anyhow::{Context, Result, ensure};
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::Command,
};

/// A verified update. On Linux it is already in place; on macOS the new app waits beside the
/// installed one until [`Installed::switch`], just before Collie restarts.
pub(super) struct Installed {
    pub(super) note: String,
    #[cfg(target_os = "macos")]
    staged: Option<Staged>,
}

pub(super) fn install(release: &Release) -> Result<Installed> {
    let asset = release
        .asset(super::target())
        .context("Missing desktop package")?;
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    let temp = tempfile::tempdir_in(exe.parent().context("Missing install directory")?)?;
    #[cfg(target_os = "macos")]
    let temp = tempfile::tempdir()?;
    let mut r = http().get(&release.url(asset)).call()?;
    ensure!(r.status() == 200, "Download failed");
    let mut input = r.body_mut().as_reader().take(asset.bytes + 1);
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut file = tempfile::tempfile_in(temp.path())?;
    let mut count = 0;
    let mut buf = [0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        digest.update(&buf[..n]);
        file.write_all(&buf[..n])?;
    }
    let sha: String = digest
        .finish()
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect();
    ensure!(
        count == asset.bytes && sha == asset.sha256,
        "Desktop download failed verification"
    );
    use std::io::Seek;
    file.rewind()?;
    let stem = asset.name.trim_end_matches(".tar.gz");
    let folder = temp.path().join(stem);
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in archive.entries()? {
        let mut entry = entry?;
        ensure!(
            entry.header().entry_type().is_file()
                && entry.path()?.starts_with(stem)
                && entry.unpack_in(temp.path())?,
            "Unexpected package path"
        );
    }
    ensure!(
        fs::read_to_string(folder.join("REVISION"))?.trim() == release.commit,
        "Wrong desktop revision"
    );
    let binary = folder.join("collie-desktop");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    let result = Command::new(&binary).arg("--version").output()?;
    ensure!(
        result.status.success()
            && String::from_utf8_lossy(&result.stdout).trim()
                == format!("collie {}", release.version()),
        "Desktop version mismatch"
    );
    activate(&exe, &binary, release.version())
}

#[cfg(target_os = "linux")]
fn activate(exe: &Path, binary: &Path, _version: &str) -> Result<Installed> {
    let backup = exe.with_file_name(format!(
        "{}.previous",
        exe.file_name()
            .context("Missing current app")?
            .to_string_lossy()
    ));
    ensure!(!backup.is_symlink(), "Refusing to replace a linked backup");
    let staging = binary.with_extension("previous");
    fs::hard_link(exe, &staging)?;
    fs::rename(staging, &backup)?;
    // Only update a sibling launcher shipped with this desktop. A separate
    // server installation owns its own command and release journal.
    let launcher = exe.with_file_name("collie");
    let staged_launcher = binary.with_file_name("collie");
    let managed = !launcher.is_symlink()
        && fs::read(&launcher).is_ok_and(|bytes| bytes == include_bytes!("../../scripts/collie-command"));
    if managed {
        fs::set_permissions(&staged_launcher, fs::Permissions::from_mode(0o755))?;
    }
    fs::rename(binary, exe)?;
    if managed && let Err(error) = fs::rename(staged_launcher, launcher) {
        fs::rename(&backup, exe)?;
        return Err(error.into());
    }
    Ok(Installed {
        note: format!(
            "Installed. Quit and reopen Collie. Previous version saved at {}",
            backup.display()
        ),
    })
}

#[cfg(target_os = "macos")]
fn activate(exe: &Path, binary: &Path, version: &str) -> Result<Installed> {
    let app = exe
        .ancestors()
        .nth(3)
        .context("Open the installed Collie app")?;
    ensure!(
        app.extension().is_some_and(|e| e == "app"),
        "Open the installed Collie app"
    );
    // Beside the installed app, so putting it in place is a rename on the same volume. One left
    // by an update that Collie quit before restarting into is stale by now.
    let parent = app.parent().context("Open the installed Collie app")?;
    for entry in fs::read_dir(parent)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with(STAGE) && !entry.path().is_symlink() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    let dir = tempfile::Builder::new().prefix(STAGE).tempdir_in(parent)?;
    let dest = dir.path().join("Collie.app");
    let root = binary.parent().unwrap();
    let status = Command::new("bash")
        .env("COLLIE_REQUIRE_SIGN_IDENTITY", "1")
        .arg(root.join("scripts/package-mac.sh"))
        .arg("--binary")
        .arg(binary)
        .arg("--from-app")
        .arg(app)
        .arg("--output")
        .arg(&dest)
        .status()?;
    ensure!(
        status.success()
            && Command::new("codesign")
                .args(["--verify", "--strict"])
                .arg(&dest)
                .status()?
                .success(),
        "Check local signing identity and application permissions"
    );
    Ok(Installed {
        note: format!("Collie {version} is ready. Restarting…"),
        staged: Some(Staged {
            app: app.to_path_buf(),
            dir,
        }),
    })
}

/// A verified app waiting to replace the installed one.
#[cfg(target_os = "macos")]
pub(super) struct Staged {
    app: std::path::PathBuf,
    dir: tempfile::TempDir,
}

/// Where an update waits beside the installed app.
#[cfg(target_os = "macos")]
const STAGE: &str = ".collie-update.";

/// How many replaced apps to keep, the same as `scripts/dev-install.py`.
#[cfg(target_os = "macos")]
const KEEP: usize = 3;

#[cfg(target_os = "macos")]
impl Installed {
    /// The update still waiting to go in place, which the next restart uses.
    pub(super) fn staged(&mut self) -> Option<Staged> {
        self.staged.take()
    }
}

#[cfg(target_os = "macos")]
impl Staged {
    /// Moves the running app to the previous apps that `scripts/dev-install.py` also keeps, so
    /// either can be opened to go back, and puts the update in its place. Collie restarts right
    /// after, so it never runs long from a bundle that has moved.
    pub(super) fn switch(self) -> Result<std::path::PathBuf> {
        let home = std::env::var_os("HOME").context("Missing home folder")?;
        let backups = Path::new(&home).join(".cache/collie/previous-apps");
        let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
        let stamp = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            now.year(), u8::from(now.month()), now.day(), now.hour(), now.minute(), now.second()
        );
        replace(&self.app, &self.dir.path().join("Collie.app"), &backups, crate::CLIENT_VERSION, &stamp)
    }
}

/// Moves `app` into `backups` and `staged` into its place, putting `app` back if that fails.
#[cfg(target_os = "macos")]
fn replace(app: &Path, staged: &Path, backups: &Path, label: &str, stamp: &str) -> Result<std::path::PathBuf> {
    fs::create_dir_all(backups)?;
    let previous = backups.join(format!("Collie {label} {stamp}.app"));
    ensure!(!previous.exists(), "A previous app with this name already exists");
    fs::rename(app, &previous).context("Couldn't move the current Collie aside")?;
    if let Err(error) = fs::rename(staged, app) {
        fs::rename(&previous, app).context("Couldn't restore the current Collie")?;
        return Err(error).context("Couldn't put the update in place");
    }
    prune(backups);
    Ok(previous)
}

/// Keeps the newest replaced apps. Names end in their timestamp, as dev-install's do.
#[cfg(target_os = "macos")]
fn prune(backups: &Path) {
    let Ok(entries) = fs::read_dir(backups) else {
        return;
    };
    let mut apps: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && !p.is_symlink()
                && p.extension().is_some_and(|e| e == "app")
                && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("Collie "))
        })
        .collect();
    let stamp = |p: &std::path::PathBuf| {
        p.file_stem().map(|n| n.to_string_lossy().rsplit(' ').next().unwrap_or_default().to_owned())
    };
    apps.sort_by_key(stamp);
    for old in &apps[..apps.len().saturating_sub(KEEP)] {
        let _ = fs::remove_dir_all(old);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;

    fn bundle(path: &Path, text: &str) -> Result<()> {
        fs::create_dir_all(path.join("Contents"))?;
        fs::write(path.join("Contents/version"), text)?;
        Ok(())
    }

    #[test]
    fn replace_keeps_the_running_app_and_the_newest_backups() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (app, backups) = (temp.path().join("Collie.app"), temp.path().join("previous"));
        for stamp in ["20260101-000000", "20260102-000000", "20260103-000000"] {
            bundle(&backups.join(format!("Collie 0.1.0 {stamp}.app")), "old")?;
        }
        bundle(&app, "current")?;
        bundle(&temp.path().join("stage/Collie.app"), "update")?;
        let previous = replace(&app, &temp.path().join("stage/Collie.app"), &backups, "0.2.0", "20260104-000000")?;
        assert_eq!(fs::read_to_string(app.join("Contents/version"))?, "update");
        assert_eq!(fs::read_to_string(previous.join("Contents/version"))?, "current");
        let mut kept: Vec<_> = fs::read_dir(&backups)?.flatten().map(|e| e.file_name()).collect();
        kept.sort();
        assert_eq!(kept, ["Collie 0.1.0 20260102-000000.app", "Collie 0.1.0 20260103-000000.app",
                          "Collie 0.2.0 20260104-000000.app"]);
        Ok(())
    }

    #[test]
    fn replace_puts_the_app_back_when_the_update_is_missing() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = temp.path().join("Collie.app");
        bundle(&app, "current")?;
        let failed = replace(&app, &temp.path().join("missing.app"), &temp.path().join("previous"), "0.2.0", "1");
        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(app.join("Contents/version"))?, "current");
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn replace_and_retain_previous_binary() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("collie-desktop");
        let stage = temp.path().join("staged");
        fs::create_dir(&stage)?;
        let new = stage.join("collie-desktop");
        let launcher = temp.path().join("collie");
        fs::write(&launcher, include_bytes!("../../scripts/collie-command"))?;
        fs::write(stage.join("collie"), "new launcher")?;
        fs::write(&old, "previous")?;
        fs::write(&new, "updated")?;
        activate(&old, &new, "1.2.3")?;
        assert_eq!(fs::read_to_string(&old)?, "updated");
        assert_eq!(fs::read_to_string(launcher)?, "new launcher");
        assert_eq!(
            fs::read_to_string(temp.path().join("collie-desktop.previous"))?,
            "previous"
        );
        Ok(())
    }
}
