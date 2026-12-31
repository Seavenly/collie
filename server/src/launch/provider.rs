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
    os::unix::process::CommandExt,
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
        .env("COLLIE_SERVER_STATE", root)
        .env("COLLIE_SERVER_LAUNCH", stamp);
    crate::workflows::attach(command, provider, root);
    Ok(())
}

/// Codex subcommands that don't open a conversation. resume and fork do.
const CODEX_SUBCOMMANDS: &str = "agents exec e review login logout mcp plugin app-server remote-control app completion update doctor sandbox debug queue archive delete unarchive migrate-rollouts migrate-nfs-db exec-server features help";
const CODEX_UNTRACKED: &[&str] = &["-h", "--help", "-V", "--version"];

/// How a provider's command line reads, from its --help: options that take
/// one value, and options that take every value up to the next option.
struct Grammar {
    subcommands: &'static str,
    untracked: &'static [&'static str],
    value: &'static [&'static str],
    values: &'static [&'static str],
}

const CLAUDE: Grammar = Grammar {
    subcommands: SUBCOMMANDS,
    untracked: UNTRACKED,
    value: &[
        "--agent",
        "--agents",
        "--append-system-prompt",
        "--autocompact",
        "--cloud",
        "-d",
        "--debug",
        "--debug-file",
        "--effort",
        "--environment",
        "--fallback-model",
        "--from-pr",
        "--input-format",
        "--json-schema",
        "--max-budget-usd",
        "--model",
        "-n",
        "--name",
        "--output-format",
        "--permission-mode",
        "--permission-prompts",
        "--plugin-dir",
        "--plugin-url",
        "--prompt-suggestions",
        "--remote-control",
        "--remote-control-session-name-prefix",
        "-r",
        "--resume",
        "--session-id",
        "--setting-sources",
        "--system-prompt",
        "--system-prompt-snapshot",
        "--teleport",
        "-w",
        "--worktree",
    ],
    values: &[
        "--add-dir",
        "--allowedTools",
        "--allowed-tools",
        "--betas",
        "--disallowedTools",
        "--disallowed-tools",
        "--file",
        "--mcp-config",
        "--tools",
    ],
};

const CODEX: Grammar = Grammar {
    subcommands: CODEX_SUBCOMMANDS,
    untracked: CODEX_UNTRACKED,
    value: &[
        "-c",
        "--config",
        "--enable",
        "--disable",
        "--remote",
        "--remote-auth-token-env",
        "--env",
        "-m",
        "--model",
        "--local-provider",
        "-p",
        "--profile",
        "-s",
        "--sandbox",
        "-C",
        "--cd",
        "--add-dir",
        "-a",
        "--ask-for-approval",
    ],
    values: &["-i", "--image"],
};

/// Whether a typed command opens a conversation Collie should track: no
/// option that prints or runs once, and a first argument that isn't a
/// subcommand. Options can come before a subcommand, and their values never
/// count as one, so a profile or folder named review is still a value.
fn conversation(provider: &str, args: &[OsString]) -> bool {
    let grammar = if provider == "claude" {
        &CLAUDE
    } else {
        &CODEX
    };
    let mut args = args
        .iter()
        .take_while(|arg| *arg != "--")
        .map(|arg| arg.to_str().unwrap_or("?"))
        .peekable();
    let option = |arg: &&str| arg.starts_with('-');
    while let Some(arg) = args.next() {
        if !option(&arg) {
            return !grammar.subcommands.split_whitespace().any(|s| s == arg);
        }
        let (name, inline) = arg
            .split_once('=')
            .map_or((arg, false), |(name, _)| (name, true));
        if grammar.untracked.contains(&name) {
            return false;
        }
        if inline {
            continue;
        }
        if grammar.value.contains(&name) {
            args.next_if(|arg| !option(arg));
        } else if grammar.values.contains(&name) {
            while args.next_if(|arg| !option(arg)).is_some() {}
        }
    }
    true
}

// A typed command inherits the caller's umask. Handle it before the server
// installs its private-file mask or interprets any provider flags.
/// Start Claude or Codex typed by hand. In a Rex terminal a conversation gets
/// Collie's hooks and runs under this process, which keeps the terminal's
/// restart record so Rex can start it again. Anything else runs as typed.
pub(crate) fn typed(provider: &str, args: Vec<OsString>) -> Result<()> {
    // Run what the caller's PATH names, like the shell would. The terminal's
    // resume token and an outer wrapper's run are never the provider's.
    let mut cmd = Command::new(provider);
    cmd.env_remove("OSC7577_TOKEN")
        .env_remove(super::resume::RUN);
    let block = env::var("REX_BLOCK").ok().filter(|v| !v.is_empty());
    let block = block
        .filter(|_| conversation(provider, &args))
        .and_then(|block| rex::target("block", Some(&block)).ok());
    let Some(block) = block else {
        let name = if provider == "claude" {
            "Claude"
        } else {
            "Codex"
        };
        return Err(cmd.args(args).exec()).with_context(|| format!("Could not start {name}"));
    };
    let root = host::state()?;
    configure(&mut cmd, provider, &root)?;
    // Only this process reports the terminal's restart record.
    cmd.env_remove("COLLIE_SERVER_TITLE").args(args);
    let run = super::resume::follow(&root, &block, provider).ok();
    if let Some(run) = &run {
        cmd.env(super::resume::RUN, &run.id);
    }
    let status = super::resume::supervise(&mut cmd);
    drop(run);
    super::resume::exit(status?)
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
        cmd.env("COLLIE_SERVER_TITLE", &self.title);
        let review = if let Some(pr) = self.review {
            ensure!(
                !pr.contains("://"),
                "Enter a pull request as owner/repository#number."
            );
            let key = commands::coordinate(&pr)
                .context("Enter a pull request as owner/repository#number.")?;
            let db = database::initialize(root)?;
            cmd.env("COLLIE_SERVER_REVIEW", &key);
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
        cmd.env_remove("OSC7577_TOKEN")
            .env_remove(super::resume::RUN);
        let run = super::resume::follow(root, &address[1], provider).ok();
        if let Some(run) = &run {
            cmd.env(super::resume::RUN, &run.id);
        }
        let status = super::resume::supervise(&mut cmd);
        drop(run);
        if let Some((db, key)) = review {
            db.execute(
                "DELETE FROM review_launches WHERE session=? AND block=? AND provider=? AND pr=?",
                params![address[0], address[1], provider, key],
            )?;
        }
        super::resume::exit(status?)
    }
}

#[cfg(test)]
mod tests {
    use super::conversation;

    fn opens(provider: &str, args: &[&str]) -> bool {
        conversation(provider, &args.iter().map(Into::into).collect::<Vec<_>>())
    }

    #[test]
    fn only_conversations_are_tracked() {
        for args in [
            &[][..],
            &["fix the tests"],
            &["--model", "x"],
            &["--resume"],
            &["--resume", "logs"],
            &["--add-dir", "logs"],
        ] {
            assert!(opens("claude", args), "claude {args:?}");
        }
        for args in [
            &["-p", "hi"][..],
            &["--print=x"],
            &["mcp", "list"],
            &["--help"],
            &["--model", "x", "mcp"],
            &["--add-dir", "a", "b", "--model", "x", "mcp"],
        ] {
            assert!(!opens("claude", args), "claude {args:?}");
        }
        for args in [
            &[][..],
            &["fix the tests"],
            &["resume", "--last"],
            &["fork"],
            &["--", "--help"],
            &["-m", "x", "--", "exec"],
            &["-C", "app"],
            &["-p", "review", "fix it"],
            &["--profile=review"],
            &["-i", "a.png", "b.png", "--model", "x"],
        ] {
            assert!(opens("codex", args), "codex {args:?}");
        }
        for args in [
            &["exec", "hi"][..],
            &["e", "hi"],
            &["login"],
            &["mcp"],
            &["-V"],
            &["--help"],
            &["-m", "x", "exec", "hi"],
            &["--model", "x", "help", "exec"],
        ] {
            assert!(!opens("codex", args), "codex {args:?}");
        }
    }
}
