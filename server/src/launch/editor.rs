//! Today editors accept identifiers. Resolve both the path and current
//! line from the scoped notes folder, including malformed briefs for repair.
use super::{Destination, worktree};
use crate::{brief::document, host, notes, rex};
use anyhow::{Context, Result, ensure};
use rustix::fs::{AtFlags, FileType, statat};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn source(root: &Path, data: &Value) -> Result<(PathBuf, usize, String)> {
    match data["kind"].as_str() {
        Some("brief") => {
            let day = document::date(data["date"].as_str().unwrap_or_default())?;
            let folder = notes::folder(root, Path::new("briefs"))?;
            for suffix in ["json", "md"] {
                let name = format!("{day}.{suffix}");
                let meta = match statat(&folder, name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(meta) => meta,
                    Err(rustix::io::Errno::NOENT) => continue,
                    Err(e) => return Err(e.into()),
                };
                ensure!(
                    FileType::from_raw_mode(meta.st_mode) == FileType::RegularFile,
                    "The requested brief is not a regular notes file."
                );
                return Ok((
                    root.join("briefs").join(name),
                    1,
                    format!("Edit brief · {day}"),
                ));
            }
            anyhow::bail!("There is no brief file for that day.")
        }
        Some(kind @ ("inbox" | "linked")) => {
            let item = notes::inbox::item(root, data["item"].as_str())?;
            if kind == "inbox" {
                return Ok((root.join("wiki/inbox.md"), item.line, "Edit inbox".into()));
            }
            let (path, _) = item.linked(root)?;
            let name = path
                .file_name()
                .and_then(|v| v.to_str())
                .context("Invalid notes path.")?
                .chars()
                .take(80)
                .collect::<String>();
            Ok((path, 1, format!("Edit {name}")))
        }
        _ => anyhow::bail!("Choose an inbox item, its source note, or a brief."),
    }
}

fn command(template: &Value, path: &Path, line: usize) -> Result<Vec<String>> {
    let path = path.to_str().context("Invalid notes path.")?;
    if template.is_null() {
        return super::worktree::editor_command(path, line);
    }
    let invalid =
        "Set notes_editor to an argument list with one {file} and one {line} placeholder.";
    let args = template
        .as_array()
        .filter(|v| (2..=24).contains(&v.len()))
        .context(invalid)?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty() && !s.contains('\0') && s.chars().count() <= 2048)
        })
        .collect::<Option<Vec<_>>>()
        .context(invalid)?;
    for name in ["{file}", "{line}"] {
        ensure!(
            args[1..]
                .iter()
                .map(|arg| arg.matches(name).count())
                .sum::<usize>()
                == 1,
            invalid
        );
    }
    let program = host::executable(args[0])
        .context("The configured notes editor is unavailable on the Rex host.")?;
    let mut command = vec![program.to_str().context("Invalid editor path.")?.into()];
    for arg in &args[1..] {
        // Substitute the numeric value first. Never expand braces in the path.
        command.push(
            arg.replace("{line}", &line.to_string())
                .replace("{file}", path),
        );
    }
    Ok(command)
}

pub(super) async fn open(state: &Path, data: Value) -> Result<Value> {
    let anchor = data["anchor"].clone();
    let (root, title, argv) = tokio::task::spawn_blocking(move || -> Result<_> {
        let (root, options) = notes::scoped(data["scope"].as_str())?;
        let (path, line, title) = source(&root, &data)?;
        ensure!(
            path.starts_with(&root) && path.canonicalize()? == path && path.is_file(),
            "The editor needs a regular file inside the configured notes directory."
        );
        let argv = command(&options["notes_editor"], &path, line)?;
        Ok((root, title, argv))
    })
    .await??;
    let destination = if anchor.is_null() {
        Destination::Space("notes".into())
    } else {
        let address = (
            rex::target("session", anchor["session"].as_str())?,
            rex::target("block", anchor["block"].as_str())?,
        );
        let directory = worktree::directory(state, &address).await?;
        ensure!(
            directory
                .and_then(|p| p.canonicalize().ok())
                .is_some_and(|p| p.starts_with(&root)),
            "That terminal moved out of the notes directory. Select a notes terminal and try again."
        );
        Destination::Split {
            session: address.0,
            block: address.1,
        }
    };
    destination.program(&title, &root, argv).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn template_preserves_literal_braces_and_is_never_shell_interpolated() -> Result<()> {
        let path = Path::new("/notes/a {line} $USER.md");
        let argv = command(&json!(["/bin/sh", "{file}:{line}"]), path, 4)?;
        assert_eq!(argv[1], "/notes/a {line} $USER.md:4");
        for invalid in [
            json!(["vi", "{file}"]),
            json!(["vi", "{line}", "{file}", "{line}"]),
            json!(["vi", "{file}:{line}", null]),
        ] {
            assert!(command(&invalid, path, 2).is_err());
        }
        Ok(())
    }
}
