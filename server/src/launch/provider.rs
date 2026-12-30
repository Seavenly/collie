//! Execute providers directly. A prompt is consumed at most once and never
//! interpolated into a shell command.
use super::settings;
use crate::{commands, database, host, rex};
use anyhow::{Context, Result, ensure};
use rusqlite::params;
use rustix::fs::{self, AtFlags, Mode, OFlags};
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::Read,
    os::unix::process::{CommandExt, ExitStatusExt},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use uuid::Uuid;

const SUBCOMMANDS: &str = "accept-program agents attach auth auto-mode doctor gateway import install logs mcp plugin plugins purge respawn rm setup-token stop kill ultrareview update upgrade";
const UNTRACKED: &[&str] = &[
    "-p",
    "--print",
    "-v",
    "--version",
    "-h",
    "--help",
    "--bg",
    "--background",
    "--settings",
];

fn command(provider: &str) -> Result<Command> {
    let program = host::executable(provider)
        .with_context(|| format!("{provider} is unavailable on the Rex host."))?;
    Ok(Command::new(program))
}

fn configure(command: &mut Command, provider: &str, root: &Path) -> Result<()> {
    let (args, stamp) = settings::arguments(provider, root)?;
    command
        .args(args)
        .env("COLLIE_HQ_STATE", root)
        .env("COLLIE_HQ_LAUNCH", stamp);
    crate::workflows::attach(command, provider, root);
    Ok(())
}

// A typed command inherits the caller's umask. Handle it before the server
// installs its private-file mask or interprets any provider flags.
pub(crate) fn claude(args: Vec<OsString>) -> Result<()> {
    let mut cmd = command("claude")?;
    let subcommand = args
        .first()
        .and_then(|arg| arg.to_str())
        .is_some_and(|arg| SUBCOMMANDS.split_whitespace().any(|s| s == arg));
    let passthrough = args
        .iter()
        .filter_map(|a| a.to_str())
        .any(|arg| UNTRACKED.contains(&arg.split('=').next().unwrap()));
    if !subcommand && !passthrough && env::var_os("REX_BLOCK").is_some_and(|v| !v.is_empty()) {
        configure(&mut cmd, "claude", &host::state()?)?;
        cmd.env_remove("COLLIE_HQ_TITLE");
    }
    Err(cmd.args(args).exec()).context("Could not start Claude")
}

#[derive(clap::Args)]
pub(crate) struct Interactive {
    #[arg(value_parser=["claude","codex"])]
    provider: String,
    #[arg(long)]
    title: String,
    #[arg(long)]
    review: Option<String>,
    #[arg(long,default_value="walkthrough",value_parser=["walkthrough","quick","detailed","feedback"])]
    review_depth: String,
    #[arg(long)]
    prompt_ticket: Option<String>,
    #[arg(long)]
    state: PathBuf,
}

fn consume(root: &Path, ticket: &str) -> Result<String> {
    ensure!(commands::valid(ticket), "Invalid first message ticket.");
    let dir = fs::open(
        root.join("launch-prompts"),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )?;
    let claimed = format!("{ticket}.{}", Uuid::new_v4().simple());
    fs::renameat(&dir, ticket, &dir, claimed.as_str())
        .context("The first message was already used or has expired.")?;
    let opened = fs::openat(
        &dir,
        claimed.as_str(),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    );
    // Once open, only the descriptor is needed. Remove even invalid claims.
    fs::unlinkat(&dir, claimed.as_str(), AtFlags::empty())?;
    let file = File::from(opened?);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.modified()?.elapsed().unwrap_or_default() < Duration::from_secs(120),
        "The first message ticket has expired."
    );
    let mut body = String::new();
    file.take(8193).read_to_string(&mut body)?;
    ensure!(
        body.len() <= 8192 && !body.contains('\0'),
        "Invalid first message."
    );
    Ok(body)
}

fn review_prompt(provider: &str, key: &str, depth: &str, prompt: &str) -> String {
    let (repo, number) = key.split_once('#').unwrap();
    if provider == "claude" && matches!(depth, "quick" | "detailed") {
        let mut command = format!("/review-flow {number} --repo {repo}");
        if depth == "quick" {
            command.push_str(" --depth quick")
        }
        let focus = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        if !focus.is_empty() {
            command.push_str(&format!(" --focus {}", settings::quote(&focus)))
        }
        return command;
    }
    let url = format!("https://github.com/{repo}/pull/{number}");
    let mut message = match depth {
        "detailed" => format!(
            "Review {url} in depth. Read the changed files, relevant callers, and tests. Start with actionable findings and file and line references, then list open questions and any behavior you could not verify."
        ),
        "quick" => format!(
            "Do a quick review of {url}. Focus on consequential correctness risks in changed code and its immediate callers. Start with actionable findings and file and line references. If there are no findings, say so and state what you could not verify."
        ),
        "feedback" => format!(
            "Draft a response to the new feedback on {url}. Identify unresolved requests from reviewers and link to the relevant threads. For each, propose the code change or reply you would make, flag conflicting requests, and wait for me to decide what to apply."
        ),
        _ => format!(
            "Walk me through {url}. Summarize the changes and their intent, note risks or missing tests, and wait for my questions."
        ),
    };
    message.push_str(" Read the PR without changing files or posting to GitHub.");
    if !prompt.is_empty() {
        message.push_str("\n\n");
        message.push_str(prompt)
    }
    message
}

impl Interactive {
    pub(crate) async fn run(self) -> Result<()> {
        let address = rex::terminal().await?;
        let root = &self.state;
        let provider = &self.provider;
        let mut cmd = command(provider)?;
        configure(&mut cmd, provider, root)?;
        cmd.env("COLLIE_HQ_TITLE", &self.title);
        let review = if let Some(pr) = self.review {
            ensure!(
                !pr.contains("://"),
                "Enter a pull request as owner/repository#number."
            );
            let key = commands::coordinate(&pr)
                .context("Enter a pull request as owner/repository#number.")?;
            let db = database::initialize(root)?;
            cmd.env("COLLIE_HQ_REVIEW", &key);
            Some((db, key))
        } else {
            None
        };
        let mut prompt = self
            .prompt_ticket
            .as_deref()
            .map(|ticket| consume(root, ticket))
            .transpose()?
            .unwrap_or_default();
        if let Some((db, key)) = &review {
            prompt = review_prompt(provider, key, &self.review_depth, &prompt);
            db.execute(
                "INSERT INTO review_launches(pr,provider,session,block) VALUES(?,?,?,?)",
                params![key, provider, address[0], address[1]],
            )?;
        }
        if !prompt.is_empty() {
            cmd.arg("--").arg(prompt);
        }
        // A restart resumes the conversation and never sends this prompt again.
        // Only this wrapper reports the terminal's restart record.
        let _ = super::resume::follow(root, &address, provider);
        cmd.env_remove("OSC7577_TOKEN");
        let status = cmd.status();
        if let Some((db, key)) = review {
            db.execute(
                "DELETE FROM review_launches WHERE session=? AND block=? AND provider=? AND pr=?",
                params![address[0], address[1], provider, key],
            )?;
        }
        let status = status?;
        std::process::exit(
            status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)),
        )
    }
}
