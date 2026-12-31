//! Test support: disposable Git repositories, the device renumbering that a
//! macOS restart causes, and lock checks that allow for starting processes.
use std::path::{Path, PathBuf};

pub(crate) fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

pub(crate) fn repository() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().canonicalize().unwrap().join("main");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(
        &main,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    (dir, main)
}

/// Replace the repository with a new one at the same path.
pub(crate) fn recreate(main: &Path) {
    // Keep the old checkout alive in the tempdir so the filesystem cannot
    // immediately reuse its worktree and Git directory inode numbers.
    std::fs::rename(main, main.with_file_name("original")).unwrap();
    std::fs::create_dir(main).unwrap();
    git(main, &["init", "-q", "-b", "main"]);
    git(
        main,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
}

/// Run on a blocking thread of a runtime, as the server does.
pub(crate) fn blocking<T: Send + 'static>(test: impl FnOnce() -> T + Send + 'static) -> T {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let task = runtime.spawn_blocking(test);
    runtime.block_on(task).unwrap()
}

/// What a macOS restart does to a saved device number.
pub(crate) const RENUMBERED: u64 = 2;

/// Whether `check` holds within two seconds. On macOS a process that
/// another test is starting briefly holds a copy of every open descriptor,
/// so a lock released here can stay held for a moment.
pub(crate) fn eventually(mut check: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        if check() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
