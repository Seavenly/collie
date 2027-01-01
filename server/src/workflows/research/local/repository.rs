//! Git object reads only. No checkout, worktree file access, smudge filters,
//! symlink resolution, replacement refs, submodule traversal or remote fetch.
use super::*;
use crate::git;

const FILE: usize = 256 * 1024;
const TOTAL: usize = 6 * 1024 * 1024;

fn command(root: &Path) -> Result<Command> {
    let mut cmd = git::command(root)?;
    cmd.env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .args([
            "--no-replace-objects",
            "--literal-pathspecs",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "gc.auto=0",
        ]);
    Ok(cmd)
}

async fn git_output(root: &Path, args: &[&str], limit: u64) -> Result<Vec<u8>> {
    let mut cmd = command(root)?;
    cmd.args(args);
    provider::output(cmd, limit, 2, false)
        .await
        .context("Cannot read selected Git objects")
}

fn allowed_path(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > 256 {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    lower.split('/').all(|s| {
        !s.is_empty()
            && !s.starts_with(['.', '-'])
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_- .@".contains(&c))
            && !matches!(
                s,
                "node_modules" | "target" | "vendor" | "dist" | "build" | "private"
            )
    }) && ![
        "credential",
        "password",
        "secret",
        "firebase",
        "google-services",
        "googleservice-info",
        "id_rsa",
        "id_ed25519",
        "keystore",
        "keychain",
        "private_key",
        "private-key",
    ]
    .iter()
    .any(|s| lower.contains(s))
        && !review::private_text(raw)
}

fn source_file(path: &str) -> bool {
    if !allowed_path(path) {
        return false;
    }
    const EXTENSIONS: &[&str] = &[
        "rs", "py", "rb", "js", "jsx", "mjs", "ts", "tsx", "java", "kt", "swift", "dart", "go",
        "c", "cc", "cpp", "h", "hpp", "cs", "php", "scala", "sh", "lua", "md", "rst", "txt", "css",
        "scss", "html", "vue", "svelte", "sql", "proto",
    ];
    let name = path.rsplit('/').next().unwrap();
    matches!(
        name,
        "Cargo.toml" | "pyproject.toml" | "package.json" | "go.mod" | "README"
    ) || name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

pub(super) async fn manifest(config: &V, experiments: bool) -> Result<V> {
    let path = config["repo"]
        .as_str()
        .context("Select an absolute repository root")?;
    ensure!(
        Path::new(path).is_absolute() && !path.chars().any(char::is_control),
        "Select an absolute repository root"
    );
    let root = Path::new(path)
        .canonicalize()
        .context("Repository not found")?;
    let repo = root.to_str().context("Expected a UTF-8 repository path")?;
    let paths = config["paths"]
        .as_array()
        .filter(|p| (1..=16).contains(&p.len()))
        .context("Approve 1-16 relative files or directories")?;
    let mut requested = Vec::new();
    for entry in paths {
        let name = entry
            .as_str()
            .filter(|p| allowed_path(p))
            .context("Choose literal relative paths without hidden or sensitive components")?;
        requested.push(name);
    }
    let actual = git_output(&root, &["rev-parse", "--show-toplevel"], 16384).await?;
    ensure!(
        actual == format!("{repo}\n").as_bytes(),
        "Select the Git repository root"
    );
    let revision = String::from_utf8(
        git_output(&root, &["rev-parse", "--verify", "HEAD^{commit}"], 128).await?,
    )?;
    let commit = revision.trim();
    ensure!(git::revision(commit), "Invalid repository revision");
    let mut args = vec!["ls-tree", "-r", "-z", "-l", commit, "--"];
    args.extend_from_slice(&requested);
    let listing = git_output(&root, &args, 512 * 1024).await?;
    let mut files = BTreeMap::new();
    let mut total = 0;
    let mut excluded = 0;
    for raw in listing.split(|b| *b == 0).filter(|row| !row.is_empty()) {
        let Some((info, name)) = std::str::from_utf8(raw)
            .ok()
            .and_then(|row| row.split_once('\t'))
        else {
            excluded += 1;
            continue;
        };
        let fields = info.split_ascii_whitespace().collect::<Vec<_>>();
        ensure!(
            fields.len() == 4 && git::revision(fields[2]),
            "Invalid Git tree entry"
        );
        if !matches!(fields[0], "100644" | "100755")
            || fields[1] != "blob"
            || !source_file(name)
            || !fields[3].parse::<usize>().is_ok_and(|n| n <= FILE)
        {
            excluded += 1;
            continue;
        }
        ensure!(
            requested
                .iter()
                .any(|item| Path::new(name).starts_with(item)),
            "Unexpected path in Git tree"
        );
        total += fields[3].parse::<usize>()?;
        ensure!(
            total <= TOTAL && files.len() < 128,
            "Narrow the selection to at most 128 files and 6 MiB"
        );
        files.insert(name, fields[2]);
    }
    ensure!(
        requested
            .iter()
            .all(|item| files.keys().any(|name| Path::new(name).starts_with(item))),
        "Each path must include a regular source or documentation file up to 256 KiB in HEAD"
    );
    let pin = json!({"commit":commit,"repo":repo,"files":files,"experiments":experiments,"excluded":excluded});
    ensure!(
        pin.to_string().len() <= 16 * 1024,
        "Narrow the repository manifest to 16 KiB"
    );
    // Validate actual contents before approval as well as on each read.
    load(&pin).await?;
    Ok(pin)
}

pub(super) async fn load(pin: &V) -> Result<Files> {
    let root = Path::new(pin["repo"].as_str().context("No repository approved")?);
    let entries = pin["files"].as_object().context("Missing approved files")?;
    ensure!(
        root.is_absolute() && (1..=128).contains(&entries.len()),
        "Invalid pinned manifest"
    );
    let mut ids = String::new();
    for (name, id) in entries {
        ensure!(source_file(name), "Invalid local path");
        ids.push_str(
            id.as_str()
                .filter(|s| git::revision(s))
                .context("Invalid pinned blob")?,
        );
        ids.push('\n');
    }
    let mut cmd = command(root)?;
    cmd.args(["cat-file", "--batch"]);
    let bytes = provider::exchange(cmd, Some(ids.as_bytes()), (TOTAL + 16384) as u64, 3, |s| {
        s == Some(0)
    })
    .await
    .context("Pinned Git objects unavailable")?;
    let mut remaining = bytes.as_slice();
    let mut files = Files::new();
    for (name, id) in entries {
        let end = remaining
            .iter()
            .position(|b| *b == b'\n')
            .context("Missing Git object")?;
        let header = std::str::from_utf8(&remaining[..end])?;
        let (hash, size) = header
            .split_once(" blob ")
            .context("Missing pinned Git blob")?;
        let size = size.parse::<usize>()?;
        remaining = &remaining[end + 1..];
        ensure!(
            id == hash && size <= FILE && remaining.get(size) == Some(&b'\n'),
            "Mismatched Git object"
        );
        let text = std::str::from_utf8(&remaining[..size]).context("Choose UTF-8 source files")?;
        ensure!(
            !text.contains('\0')
                && !review::private_text(text)
                && !text.starts_with("version https://git-lfs.github.com/spec/"),
            "Remove files containing binary, LFS or potential credential data"
        );
        files.insert(name.clone(), text.to_owned());
        remaining = &remaining[size + 1..];
    }
    ensure!(remaining.is_empty(), "Unexpected extra Git data");
    Ok(files)
}
