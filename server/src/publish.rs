use crate::{database, host};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{
    fs::{self, File},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub(crate) fn directory(root: &Path, db: &mut Connection, address: [String; 2]) -> Result<PathBuf> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    database::check(&tx)?;
    tx.execute(
        "INSERT INTO reports(id,session,block,agent) VALUES (?1,?2,?3,
        (SELECT id FROM agent_sessions WHERE session=?2 AND block=?3 AND archived_at IS NULL
         ORDER BY rowid DESC LIMIT 1)) ON CONFLICT DO NOTHING",
        params![host::random_hex::<24>()?, address[0], address[1]],
    )?;
    let id: String = tx.query_row(
        "SELECT id FROM active_reports WHERE session=? AND block=?",
        address,
        |r| r.get(0),
    )?;
    tx.commit()?;
    ensure!(
        id.len() == 48 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid report identifier."
    );
    private_dir(&root.canonicalize()?.join("reports").join(id))
}

fn private_dir(path: &Path) -> Result<PathBuf> {
    host::create(path)?;
    ensure!(
        path.canonicalize()? == path,
        "The task report directory must stay inside Collie Server storage."
    );
    Ok(path.to_owned())
}

fn source(path: &Path) -> Result<File> {
    ensure!(
        path.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("html") || s.eq_ignore_ascii_case("htm")),
        "Choose an HTML file to publish."
    );
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "The report must be a regular HTML file."
    );
    Ok(file)
}

pub fn report(
    root: &Path,
    db: &mut Connection,
    address: [String; 2],
    file: Option<&Path>,
    url: bool,
) -> Result<()> {
    let input = file.map(source).transpose()?;
    let folder = directory(root, db, address)?;
    if let Some(mut file) = input {
        let staging = private_dir(&folder.parent().unwrap().join(".staging"))?;
        let mut pending = tempfile::NamedTempFile::new_in(staging)?;
        std::io::copy(&mut file, &mut pending)?;
        pending.as_file().sync_all()?;
        pending.persist(folder.join("index.html"))?;
        let id = folder
            .file_name()
            .and_then(|s| s.to_str())
            .context("Missing report identifier")?;
        let link = collie_protocol::report_link::ReportLink::new(id, None)
            .and_then(|link| collie_protocol::reference::Entity::Report(link).url(&host::reference_id(root).ok()?))
            .unwrap_or_else(||format!("collie://report/{id}"));
        if url {
            println!("{link}");
        } else {
            println!(
                "Published the task report. \x1b]8;;{link}\x1b\\Open task report in Collie\x1b]8;;\x1b\\"
            );
        }
    } else {
        println!("{}", folder.display());
    }
    Ok(())
}
