//! Commands invoked locally by agents, including while the service is offline.
//! Parse and execute once, including when invoked through a legacy alias.
#[cfg(target_os = "linux")]
mod adopt;
pub(crate) mod decisions;
mod dismissals;
pub mod hooks;
mod patch;
mod pins;
pub(crate) use pins::line as title_line;
mod inspect;
pub(crate) mod retro;
mod session;
mod tasks;
pub(crate) mod workflow_gate;
use crate::{database, host, publish, rex};
use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{ffi::OsString, path::PathBuf};

#[derive(Parser)]
#[command(
    version,
    about = "Manage Collie workspaces, agent sessions and terminal attention."
)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Gather retrospective evidence and maintain the private learning history
    #[command(subcommand)]
    Retro(retro::Command),
    /// Preview, launch or inspect a Collie workflow
    Workflow(crate::workflows::Cli),
    #[command(hide = true)]
    WorkflowVm,
    #[command(hide = true)]
    WorkflowSupervisor {
        parent: u32,
        program: PathBuf,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
    #[command(hide = true)]
    WorkflowFixture,
    /// Serve the workspace on loopback
    Serve {
        /// Listen on this TCP port, or choose an available port with 0
        #[arg(long, default_value_t = 8765)]
        port: u16,
    },
    /// Adopt idle, untracked Codex conversations in local Rex terminals
    #[cfg(target_os = "linux")]
    Adopt {
        /// List eligible terminal titles without registering them
        #[arg(long)]
        dry_run: bool,
    },
    /// Test a workspace upgrade on an in-memory copy without changing the database
    CheckUpgrade { database: PathBuf },
    /// Remove the Claude Code status line earlier releases used for usage
    SetupClaudeUsage,
    #[command(hide = true)]
    RecordClaude { root: PathBuf },
    /// Launch Claude Code with Collie hooks and pass all arguments to Claude
    Claude,
    /// Launch Codex with Collie hooks and pass all arguments to Codex
    Codex,
    /// Read a Claude Code hook event from standard input
    ClaudeHook,
    /// Read a Codex hook event from standard input
    CodexHook,
    /// Print opt-in settings for Claude Code
    ClaudeSettings,
    /// Print the Codex hooks.json fragment for session tracking
    CodexHooks,
    #[command(hide = true)]
    LaunchInteractive(crate::launch::provider::Interactive),
    #[command(hide = true)]
    ConversationTicket(crate::launch::resume::conversation::Ticket),
    #[command(hide = true)]
    ResumeTicket(crate::launch::resume::Ticket),
    /// Start a conversation again in the terminal Rex restored after a restart
    #[command(hide = true)]
    Restore(crate::launch::resume::Restore),
    /// Show whether Rex will start each running conversation again after a restart
    RestoreStatus {
        #[arg(long)]
        json: bool,
    },
    /// Restart the conversation with current hooks after two consecutive idle checks
    Restart {
        #[arg(long)]
        conversation: String,
        /// Retained for compatibility. Restarts always wait for idle.
        #[arg(long, hide = true, conflicts_with = "cancel")]
        when_idle: bool,
        /// Withdraw a queued restart
        #[arg(long)]
        cancel: bool,
    },
    /// Print a sample Today brief
    BriefExample {
        #[arg(long)]
        date: String,
    },
    /// Validate a Today brief
    CheckBrief {
        #[arg(long)]
        date: String,
        file: PathBuf,
    },
    /// Save a brief from its standup terminal
    PublishBrief {
        #[arg(long)]
        run: String,
        file: PathBuf,
    },
    /// Print the agent skill shipped with this version of Collie
    Skill,
    /// Print "release COMMIT" for a published build, otherwise "local [COMMIT]"
    #[command(hide = true)]
    BuildRevision,
    /// Read, check and edit the notes inbox (wiki/inbox.md) without committing
    Inbox(crate::today::edit::Inbox),
    /// Print the directory for this task’s report and assets
    ReportDir,
    /// Build a review link for a pull request or local patch
    ReportPatchLink(patch::Patch),
    /// Read the entity named by a host-qualified Collie URL as JSON
    Inspect { reference: String },
    /// Describe a session by ID, unique prefix or conversation ID
    Session {
        reference: String,
        #[arg(long)]
        json: bool,
    },
    /// Associate a pull request with an agent session
    LinkPr {
        pr: String,
        #[arg(long)]
        remove: bool,
        /// Mark this conversation as reviewing the pull request
        #[arg(long)]
        review: bool,
        /// Target a tracked conversation by ID instead of the current terminal
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
    },
    /// Keep a URL with an agent session
    Link {
        url: String,
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long)]
        remove: bool,
        /// Target a tracked conversation by ID instead of the current terminal
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
    },
    /// List links for an agent session
    Links {
        /// Target a tracked conversation by ID instead of the current terminal
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
    },
    /// Name an agent session
    Rename {
        name: String,
        /// Target a tracked conversation by ID instead of the current terminal
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
    },
    /// List requests dismissed in Collie
    Dismissals {
        #[arg(long, default_value_t = 20, allow_negative_numbers = true)]
        limit: i64,
        #[arg(long,value_parser=["brief","reply","tool","approval","ask"])]
        source: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Publish an HTML file as this task’s report
    PublishReport {
        file: PathBuf,
        /// Print only the portable report URL
        #[arg(long)]
        url: bool,
    },
    /// Record a question for this terminal
    Ask(Ask),
    /// Read, wait for, reply to or settle one interactive decision
    Decision(decisions::Decision),
    /// Acknowledge the exact answers in a previously inspected inbox reference
    AckInbox { reference: String },
    /// Record or remove a dependency on another Collie session
    DependsOn {
        session: String,
        #[arg(long)]
        remove: bool,
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Publish progress and decisions for the tracked task
    UpdateTask {
        summary: Option<String>,
        /// Record a decision, repeating the flag for more decisions
        #[arg(long)]
        decision: Vec<String>,
        /// Remove the saved summary
        #[arg(long)]
        clear: bool,
    },
    /// Pin a decision to this conversation
    Decided(Note),
    /// Pin a note to this conversation
    Fyi(Note),
    /// List questions and notes for this conversation
    Pins {
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 100)]
        limit: i64,
    },
    /// Record a reply to a question by ID or "last"
    Answer {
        id: String,
        /// Keep this answer in the pin history
        #[arg(long)]
        answer: Option<String>,
    },
    /// Park this terminal until a timer expires or the wait is cleared
    Wait {
        note: String,
        #[arg(long,group="timer",required_unless_present_any=["until","until_cleared"])]
        seconds: Option<i64>,
        /// Duration or local time on the Rex host
        #[arg(long, group = "timer")]
        until: Option<String>,
        #[arg(long, group = "timer")]
        until_cleared: bool,
        #[arg(long)]
        link: Option<String>,
        /// Target a tracked conversation by ID instead of the current terminal
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
    },
    /// Wait for approval, merge or any change to a GitHub pull request
    WaitPr {
        pr: String,
        #[arg(long = "for", default_value = "approval", value_parser = ["approval", "merge", "change"])]
        condition: String,
        #[arg(long, default_value = "")]
        note: String,
        /// Target a tracked conversation by ID instead of the current terminal
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
    },
    /// Show this terminal’s current wait
    ShowWait,
    /// Clear this terminal’s wait
    ClearWait,
}

#[derive(Args)]
struct Note {
    body: String,
    /// Stable event ID for deduplication
    #[arg(long)]
    key: Option<String>,
}

#[derive(Args)]
struct Ask {
    /// Send this question to the interactive decision inbox
    #[arg(long)]
    decision: bool,
    /// Mark this decision as blocking further work
    #[arg(long, requires = "decision")]
    blocking: bool,
    #[command(flatten)]
    note: Note,
    /// Also post to the notification center
    #[arg(long)]
    notify: bool,
    /// Open this pull request at the question
    #[arg(long, value_name = "OWNER/REPO#N")]
    review: Option<String>,
    /// Repository-relative path in the review
    #[arg(long, value_name = "PATH")]
    file: Option<String>,
    /// Changed text to find in the file
    #[arg(long, value_name = "TEXT")]
    find: Option<String>,
    /// Brief context for comparing the choices
    #[arg(long, default_value = "")]
    context: String,
    /// Add a choice, repeating the flag for more choices
    #[arg(long, value_name = "KEY=TEXT")]
    option: Vec<String>,
    /// Highlight a choice
    #[arg(long, value_name = "KEY")]
    recommend: Option<String>,
}

pub enum Dispatch {
    Done,
    Serve(u16),
    Hook(&'static str),
}

pub fn run(args: impl Iterator<Item = OsString>) -> Result<Dispatch> {
    let mut args = args.peekable();
    let name = args.next();
    // Preserve every argument including --, --help and non-UTF-8 paths.
    // Providers must also inherit the caller's umask.
    if let Some(provider) = args
        .peek()
        .and_then(|s| s.to_str())
        .filter(|s| matches!(*s, "claude" | "codex"))
        .map(str::to_owned)
    {
        args.next();
        crate::launch::provider::typed(&provider, args.collect())?;
        return Ok(Dispatch::Done);
    }
    let cli = Cli::parse_from(name.into_iter().chain(args));
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    Ok(match cli.action {
        Action::Workflow(cli) => {
            cli.run()?;
            Dispatch::Done
        }
        Action::WorkflowSupervisor {
            parent,
            program,
            args,
        } => {
            crate::workflows::supervise(parent, program, args)?;
            Dispatch::Done
        }
        Action::WorkflowVm => {
            crate::workflows::vm()?;
            Dispatch::Done
        }
        Action::WorkflowFixture => {
            crate::workflows::fixture()?;
            Dispatch::Done
        }
        Action::Serve { port } => Dispatch::Serve(port),
        #[cfg(target_os = "linux")]
        Action::Adopt { dry_run } => {
            let titles = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(adopt::scan(&host::state()?, dry_run))?;
            println!("{}", serde_json::to_string(&titles)?);
            Dispatch::Done
        }
        Action::CheckUpgrade { database } => {
            database::check_upgrade(&database)?;
            Dispatch::Done
        }
        Action::CodexHook => Dispatch::Hook("codex"),
        Action::ClaudeHook => Dispatch::Hook("claude"),
        Action::Claude | Action::Codex => unreachable!("Provider arguments bypass parsing"),
        Action::SetupClaudeUsage => {
            crate::usage::setup()?;
            Dispatch::Done
        }
        Action::RecordClaude { root } => {
            crate::usage::record(&root);
            Dispatch::Done
        }
        Action::Retro(cmd) => {
            retro::run(cmd)?;
            Dispatch::Done
        }
        Action::Skill => {
            print!("{}", include_str!("../../skills/collie/SKILL.md"));
            Dispatch::Done
        }
        Action::BuildRevision => {
            println!("{}", env!("COLLIE_BUILD").trim_end());
            Dispatch::Done
        }
        Action::Inbox(inbox) => {
            crate::today::edit::run(inbox)?;
            Dispatch::Done
        }
        action => {
            execute(action)?;
            Dispatch::Done
        }
    })
}

#[tokio::main(flavor = "current_thread")]
async fn execute(action: Action) -> Result<()> {
    match action {
        Action::ClaudeSettings | Action::CodexHooks => {
            crate::launch::settings::print(if matches!(action, Action::ClaudeSettings) {
                "claude"
            } else {
                "codex"
            })?;
            return Ok(());
        }
        Action::LaunchInteractive(launch) => return launch.run().await,
        Action::ConversationTicket(ticket) => return ticket.run().await,
        Action::ResumeTicket(ticket) => return ticket.run().await,
        Action::Restore(restore) => return restore.run().await,
        _ => (),
    }
    if let Action::ReportPatchLink(patch) = action {
        println!("{}", patch.link().await?);
        return Ok(());
    }
    if let Action::BriefExample { date } = action {
        println!(
            "{}",
            serde_json::to_string_pretty(&crate::brief::document::example(&date)?)?
        );
        return Ok(());
    }
    if let Action::CheckBrief { date, file } = action {
        crate::brief::document::checked(&file, &date)?;
        println!("ok");
        return Ok(());
    }
    let root = host::state()?;
    let mut db = database::initialize(&root)?;
    use serde_json::json;
    match action {
        Action::PublishBrief { run, file } => {
            let address = rex::terminal().await?;
            let path = crate::brief::publish(&mut db, &run, &address, &file).await?;
            println!("{}", path.display());
            return Ok(());
        }
        Action::Restart {
            conversation,
            cancel,
            ..
        } => {
            let result = crate::launch::resume::deferred::cli(&mut db, &conversation, cancel)?;
            println!("{result}");
            return Ok(());
        }
        Action::RestoreStatus { json } => {
            let rows = crate::launch::resume::restore_status(&db).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for row in &rows {
                    let mark = if row["ready"] == true { "ready" } else { "not ready" };
                    let title = row["title"].as_str().unwrap_or_default();
                    let reason = row["reason"].as_str().unwrap_or_default();
                    println!("{mark:<10} {title}  {reason}");
                }
            }
            return Ok(());
        }
        Action::Inspect { reference } => {
            let result = inspect::read(&root, &mut db, &reference).await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            return Ok(());
        }
        Action::Session { reference, json } => {
            session::show(&root, &mut db, &reference, json)?;
            return Ok(());
        }
        Action::Dismissals {
            limit,
            source,
            json,
        } => {
            dismissals::list(&db, limit, source, json)?;
            return Ok(());
        }
        Action::LinkPr { .. }
        | Action::Link { .. }
        | Action::Links { .. }
        | Action::Rename { .. } => {
            tasks::run(&mut db, action).await?;
            return Ok(());
        }
        Action::Wait {
            note,
            seconds,
            until,
            until_cleared,
            link,
            conversation,
        } => {
            crate::waits::cli(&mut db,conversation,json!({"note":note,"seconds":seconds,"when":until,"manual":until_cleared,"link":link})).await?;
            return Ok(());
        }
        Action::WaitPr {
            pr,
            condition,
            note,
            conversation,
        } => {
            crate::waits::cli(
                &mut db,
                conversation,
                json!({"note":note,"pr":pr,"condition":condition}),
            )
            .await?;
            return Ok(());
        }
        _ => (),
    }
    let address = rex::terminal().await?;
    match action {
        Action::AckInbox { reference } => {
            decisions::batch::ack(&root, &mut db, address, &reference)?
        }
        Action::Decision(args) => decisions::run(&mut db, address, args).await?,
        Action::DependsOn {
            session,
            remove,
            reason,
        } => decisions::dependency(&mut db, address, &session, remove, &reason)?,
        Action::ShowWait => println!("{}", crate::waits::show(&db, address)?),
        Action::ReportDir => publish::report(&root, &mut db, address, None, false)?,
        Action::PublishReport { file, url } => {
            publish::report(&root, &mut db, address, Some(&file), url)?
        }
        command => {
            let behavior = if matches!(command, Action::Pins { .. }) {
                TransactionBehavior::Deferred
            } else {
                TransactionBehavior::Immediate
            };
            let tx = db.transaction_with_behavior(behavior)?;
            database::check(&tx)?;
            let result = match command {
                Action::UpdateTask {
                    summary,
                    decision,
                    clear,
                } => {
                    update_task(&tx, address, summary, decision, clear)?;
                    None
                }
                Action::ClearWait => {
                    tx.execute("DELETE FROM waits WHERE id IN (SELECT id FROM active_waits WHERE session=? AND block=?)",address)?;
                    None
                }
                Action::ReportDir | Action::PublishReport { .. } => unreachable!(),
                command => Some(pins::run(&tx, address, command)?),
            };
            tx.commit()?;
            if let Some(line) = result {
                println!("{line}");
            }
        }
    }
    Ok(())
}

pub(crate) fn active_agent(db: &Connection, session: &str, block: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT id FROM agent_sessions WHERE session=? AND block=? AND archived_at IS NULL
        ORDER BY rowid DESC LIMIT 1",
            [&session, &block],
            |r| r.get(0),
        )
        .optional()?)
}

fn update_task(
    db: &Connection,
    [session, block]: [String; 2],
    summary: Option<String>,
    decisions: Vec<String>,
    clear: bool,
) -> Result<()> {
    let decisions: Vec<_> = decisions.iter().map(|s| s.trim()).collect();
    let text = summary.as_deref().unwrap_or_default().trim();
    if clear {
        ensure!(
            summary.is_none() && decisions.is_empty(),
            "Choose either a task summary or --clear."
        );
    } else {
        ensure!(
            (1..=2048).contains(&text.chars().count()),
            "Supply a task summary of 1–2,048 characters or use --clear."
        );
        ensure!(
            decisions.len() <= 8
                && decisions
                    .iter()
                    .all(|d| (1..=320).contains(&d.chars().count())),
            "Include up to eight decisions of 1–320 characters each."
        );
    }
    let agent = active_agent(db, &session, &block)?
        .context("This terminal has no tracked Claude or Codex task.")?;
    if clear {
        db.execute("DELETE FROM agent_standing WHERE agent=?", [&agent])?;
        db.execute("DELETE FROM agent_last_reply WHERE agent=?", [&agent])?;
    } else {
        db.execute("INSERT INTO agent_standing(agent,summary,decisions,updated) VALUES(?,?,?,?)
            ON CONFLICT(agent) DO UPDATE SET summary=excluded.summary, decisions=excluded.decisions, updated=excluded.updated",
            params![agent,text,serde_json::to_string(&decisions)?,jiff::Timestamp::now().as_second()])?;
    }
    Ok(())
}
