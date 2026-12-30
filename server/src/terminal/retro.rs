//! Local-only retrospective evidence and decisions. The ledger has no network
//! endpoint or execution path. A consuming agent verifies changes in source.
mod context;
mod ledger;

use crate::host;
use anyhow::{Context, Result, ensure};
use clap::{Subcommand, ValueEnum};
use serde_json::Value;
use std::io::Read;

pub(crate) const SKILLS: [(&str, &str); 2] = [
    (
        "collie-retro",
        include_str!("../../../skills/collie-retro/SKILL.md"),
    ),
    (
        "collie-retro-consume",
        include_str!("../../../skills/collie-retro-consume/SKILL.md"),
    ),
];

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Print the capture skill, or the consumer with --consume
    Skill {
        #[arg(long)]
        consume: bool,
    },
    /// Inspect a reference or the current agent and discover linked evidence
    Context {
        reference: Option<String>,
        #[arg(long,value_parser=clap::value_parser!(u8).range(1..=30))]
        days: Option<u8>,
        #[arg(long, requires = "days")]
        profile: Option<String>,
    },
    /// Record a private proposal from JSON on stdin
    Save,
    /// Filter the history. Pending includes proposed, accepted and watching
    List {
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        pattern: Option<String>,
        #[arg(long)]
        source: Option<String>,
        #[arg(long, conflicts_with = "status")]
        pending: bool,
        #[arg(long)]
        status: Option<Status>,
        #[arg(long,default_value_t=30,value_parser=clap::value_parser!(u16).range(1..=100))]
        limit: u16,
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    /// Find recent retros, including clean sessions with no findings
    Recent {
        #[arg(long)]
        source: Option<String>,
        #[arg(long,default_value_t=10,value_parser=clap::value_parser!(u16).range(1..=100))]
        limit: u16,
    },
    /// Read a capture with the full history of its findings
    Show { id: String },
    /// Record a choice or verified outcome against an exact finding version
    Set {
        finding: i64,
        status: Status,
        #[arg(long)]
        version: i64,
        #[arg(long)]
        note: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Status {
    Proposed,
    Accepted,
    Watching,
    Deferred,
    Declined,
    Implemented,
    Reverted,
}
impl Status {
    fn name(self) -> String {
        self.to_possible_value().unwrap().get_name().to_owned()
    }
}

#[tokio::main(flavor = "current_thread")]
pub(super) async fn run(cmd: Command) -> Result<()> {
    if let Command::Skill { consume } = cmd {
        print!("{}", SKILLS[usize::from(consume)].1);
        return Ok(());
    }
    let root = host::state()?;
    let output = match cmd {
        Command::Context {
            reference,
            days,
            profile,
        } => context::read(&root, reference, days, profile).await?,
        Command::Save => {
            let mut data = Vec::new();
            std::io::stdin().take(65537).read_to_end(&mut data)?;
            ensure!(data.len() <= 65536, "A retro must fit in 64 KiB");
            let capture: Value =
                serde_json::from_slice(&data).context("Expected retro JSON on stdin")?;
            ledger::save(
                &mut ledger::open(&root)?,
                &host::reference_id(&root)?,
                capture,
            )?
        }
        Command::Recent { source, limit } => crate::projection::rows(
            &ledger::open(&root)?,
            "SELECT id,source,summary,created FROM captures WHERE ?1 IS NULL OR source=?1 ORDER BY rowid DESC LIMIT ?2",
            rusqlite::params![source,limit],
        )?.into(),
        Command::List { .. } => ledger::list(&ledger::open(&root)?, cmd)?,
        Command::Show { id } => ledger::show(&ledger::open(&root)?, &id)?,
        Command::Set {
            finding,
            status,
            version,
            note,
        } => ledger::set(&mut ledger::open(&root)?, finding, version, status, &note)?,
        Command::Skill { .. } => unreachable!(),
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
