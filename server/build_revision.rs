// Shared by the client and server build scripts through include!().
// Release packaging sets COLLIE_RELEASE_REVISION to the tagged commit. Every
// other build is local and records the checked-out commit, so Settings → Updates
// never presents an unreleased build as the published version.
fn emit_build_revision() {
    use std::process::Command;
    println!("cargo:rerun-if-env-changed=COLLIE_RELEASE_REVISION");
    if let Some(revision) = std::env::var_os("COLLIE_RELEASE_REVISION") {
        let revision = revision.into_string().unwrap_or_default();
        assert!(
            revision.len() == 40
                && revision
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "COLLIE_RELEASE_REVISION must be a full lowercase commit"
        );
        println!("cargo:rustc-env=COLLIE_BUILD=release {revision}");
        return;
    }
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    // Rebuild the label when HEAD moves, including on another branch or worktree.
    // Watch only files that exist: Cargo reruns the script on every build for a missing one.
    // logs/HEAD changes on every commit, even when the branch ref is packed.
    let mut watched = vec!["HEAD".to_owned(), "logs/HEAD".to_owned(), "packed-refs".to_owned()];
    watched.extend(git(&["symbolic-ref", "-q", "HEAD"]));
    for path in watched {
        if let Some(file) = git(&["rev-parse", "--path-format=absolute", "--git-path", &path])
            .filter(|file| std::path::Path::new(file).is_file())
        {
            println!("cargo:rerun-if-changed={file}");
        }
    }
    let commit = git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_default();
    println!("cargo:rustc-env=COLLIE_BUILD=local {commit}");
}
