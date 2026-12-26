use super::catalog::{Release, http};
use anyhow::{Context, Result, ensure};
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::Command,
};

pub(super) fn install(release: &Release) -> Result<String> {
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
    let binary = folder.join("collie");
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
fn activate(exe: &Path, binary: &Path, _version: &str) -> Result<String> {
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
    fs::rename(binary, exe)?;
    Ok(format!(
        "Installed. Quit and reopen Collie. Previous version saved at {}",
        backup.display()
    ))
}

#[cfg(target_os = "macos")]
fn activate(exe: &Path, binary: &Path, version: &str) -> Result<String> {
    let app = exe
        .ancestors()
        .nth(3)
        .context("Open the installed Collie app")?;
    ensure!(
        app.extension().is_some_and(|e| e == "app"),
        "Open the installed Collie app"
    );
    let dest = app.with_file_name(format!("Collie {version}.app"));
    ensure!(!dest.exists(), "Destination already exists");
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
    Ok(format!(
        "Verified. Open {} to switch versions.",
        dest.display()
    ))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn replace_and_retain_previous_binary() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("collie");
        let new = temp.path().join("staged");
        fs::write(&old, "previous")?;
        fs::write(&new, "updated")?;
        activate(&old, &new, "1.2.3")?;
        assert_eq!(fs::read_to_string(&old)?, "updated");
        assert_eq!(
            fs::read_to_string(temp.path().join("collie.previous"))?,
            "previous"
        );
        Ok(())
    }
}
