//! Shared setup for the integration tests.
use std::{path::PathBuf, process::Command, sync::OnceLock};

/// The interpreter behind the caller's python3. The legacy writer needs
/// Python 3.10 or newer, which macOS's /usr/bin/python3 is not. Tests run it
/// by absolute path, so their restricted PATH still applies to the child.
#[allow(dead_code)]
pub fn python() -> &'static PathBuf {
    static PYTHON: OnceLock<PathBuf> = OnceLock::new();
    PYTHON.get_or_init(|| {
        let probe = Command::new("python3")
            .args([
                "-c",
                "import sys; assert sys.version_info >= (3, 10); print(sys.executable)",
            ])
            .output()
            .expect("Run python3");
        assert!(
            probe.status.success(),
            "The legacy comparison needs python3 3.10 or newer on PATH"
        );
        PathBuf::from(String::from_utf8(probe.stdout).expect("UTF-8 path").trim())
    })
}

/// A temporary directory whose path has no symlinks. Paths the server
/// resolves then match the ones a test builds. On macOS the system temporary
/// directory is under /var, a symlink to /private/var.
#[allow(dead_code)]
pub fn tempdir() -> std::io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)
}
