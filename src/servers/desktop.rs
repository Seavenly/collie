//! Remote profiles use Collie's device key and a pinned host fingerprint.
use super::*;
use crate::ssh::{Identity, SshProfile};
use std::io::Write;

pub(crate) fn identity() -> Result<Identity> {
    let root = crate::legacy::config_root().context("No Collie configuration directory")?;
    Identity::desktop(&root.join("ssh")).context("Load the desktop SSH key")
}

pub(super) fn attach(
    s: &mut State,
    id: &str,
    config: &Config,
    checked: Option<ServerForward>,
) -> Result<()> {
    let profile = config.ssh_profile()?;
    let identity = identity()?;
    s.worker.as_ref().context("Rex unavailable")?.attach_ssh(
        id,
        profile.clone(),
        identity.clone(),
    )?;
    // Register Rex first. A missing token or unavailable local listener must
    // leave the terminal usable and allow an independent server retry.
    let live = s.servers.live.entry(id.into()).or_default();
    let wake = s.servers.wake.clone().context("Client is starting")?;
    if let Some((forward, reader)) = reader(config, profile, identity, Some(wake), checked)? {
        live.forward = Some(forward);
        if id.is_empty() {
            s.servers.home_server = Some(reader);
        } else {
            live.reader = Some(reader);
        }
    }
    Ok(())
}

pub(super) fn prepare_reader(
    s: &State,
    config: &Config,
    checked: Option<ServerForward>,
) -> Result<Replacement> {
    let (forward, reader) = if config.host.is_empty() {
        (None, local_reader(s, config)?)
    } else if config.server_port.is_empty() {
        (None, None)
    } else {
        reader(
            config,
            config.ssh_profile()?,
            identity()?,
            s.servers.wake.clone(),
            checked,
        )?
        .unzip()
    };
    Ok(Replacement { forward, reader })
}

pub(super) fn restore(s: &mut State, id: &str, config: &Config) -> Result<Option<server_api::Worker>> {
    let Some((forward, reader)) = reader(
        config,
        config.ssh_profile()?,
        identity()?,
        s.servers.wake.clone(),
        None,
    )?
    else {
        return Ok(None);
    };
    s.servers
        .live
        .get_mut(id)
        .context("Server disconnected")?
        .forward = Some(forward);
    Ok(Some(reader))
}

fn reader(
    config: &Config,
    profile: SshProfile,
    identity: Identity,
    wake: Option<Waker>,
    checked: Option<ServerForward>,
) -> Result<Option<(ServerForward, server_api::Worker)>> {
    if config.server_port.is_empty() {
        return Ok(None);
    }
    let wake = wake.context("Client is starting")?;
    let forward = match checked {
        Some(forward) => forward,
        None => ServerForward::start(profile, identity, config.server_port.parse()?)?,
    };
    let worker = server_api::Worker::start(&forward.origin, Path::new(&config.token_file), move || {
        wake()
    })?;
    Ok(Some((forward, worker)))
}

// Give a replacement credential a fresh path. A failed registry write can
// never replace credentials belonging to the currently connected server.
pub(super) fn stage_token(root: &Path, cfg: &mut Config) -> Result<tempfile::TempPath> {
    ensure!(
        cfg.server_token.len() == 64 && cfg.server_token.bytes().all(|c| c.is_ascii_hexdigit()),
        "Expected a 64-character token"
    );
    std::fs::create_dir_all(root)?;
    let mut file = tempfile::Builder::new()
        .prefix("server-")
        .suffix(".token")
        .rand_bytes(24)
        .tempfile_in(root)?;
    file.write_all(cfg.server_token.as_bytes())?;
    file.as_file().sync_all()?;
    cfg.token_file = file
        .path()
        .to_str()
        .context("Invalid credential path")?
        .into();
    cfg.server_token.clear();
    Ok(file.into_temp_path())
}

// Only retire credentials minted in the registry's own directory, after the
// replacement registry has been published. Never delete a user-selected file.
pub(super) fn retire_tokens(root: &Path, old: &Registry, next: &Registry) {
    for saved in &old.servers {
        let config = &saved.config;
        let token = Path::new(&config.token_file);
        if config.fingerprint.is_empty()
            || token.parent() != Some(root)
            || next
                .servers
                .iter()
                .any(|s| s.config.token_file == config.token_file)
        {
            continue;
        }
        let generated = token
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("server-"))
            .and_then(|name| name.strip_suffix(".token"))
            .is_some_and(|name| {
                name.len() == 24 && name.bytes().all(|c| c.is_ascii_alphanumeric())
            });
        if generated
            && let Err(e) = std::fs::remove_file(token)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "Could not remove an unused Collie credential ({})",
                e.kind()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discarded_credentials_do_not_replace_saved_secrets() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut config = Config {
            server_token: "a".repeat(64),
            ..Default::default()
        };
        let saved = stage_token(dir.path(), &mut config)?.keep()?;
        assert!(!serde_json::to_string(&config)?.contains(&"a".repeat(64)));
        config.server_token = "b".repeat(64);
        let pending = stage_token(dir.path(), &mut config)?;
        assert!(config.server_token.is_empty());
        drop(pending);
        assert!(!Path::new(&config.token_file).exists());
        assert_eq!(std::fs::read_to_string(saved)?, "a".repeat(64));
        Ok(())
    }

    #[test]
    fn retire_only_unreferenced_embedded_tokens() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut cfg = Config {
            fingerprint: "pinned".into(),
            server_token: "a".repeat(64),
            ..Default::default()
        };
        let managed = stage_token(dir.path(), &mut cfg)?.keep()?;
        let mut manual = cfg.clone();
        manual.fingerprint.clear();
        manual.server_token = "b".repeat(64);
        let user = stage_token(dir.path(), &mut manual)?.keep()?;
        let old = Registry {
            servers: vec![
                Saved {
                    id: "a".into(),
                    config: cfg,
                    enabled: true,
                },
                Saved {
                    id: "b".into(),
                    config: manual,
                    enabled: true,
                },
            ],
            ..Default::default()
        };
        retire_tokens(dir.path(), &old, &old);
        assert!(managed.exists());
        retire_tokens(dir.path(), &old, &Registry::default());
        assert!(!managed.exists() && user.exists());
        Ok(())
    }

    #[test]
    #[ignore = "requires the disposable OpenSSH, Rex and Collie Server fixture"]
    fn pinned_profile_survives_restart() -> Result<()> {
        use std::time::{Duration, Instant};
        let spec: serde_json::Value =
            serde_json::from_slice(&std::fs::read(std::env::var("COLLIE_PHONE_PROFILE")?)?)?;
        let profile: SshProfile = serde_json::from_value(spec.clone())?;
        let root = PathBuf::from(std::env::var("COLLIE_FIXTURE_ROOT")?);
        ensure!(crate::legacy::config_root() == Some(root.join("collie")));
        let mut config = Config {
            name: "Test embedded SSH".into(),
            host: profile.host,
            user: profile.user,
            socket: profile.socket,
            port: profile.port.to_string(),
            fingerprint: profile.fingerprint,
            server_port: spec["hq"]["port"].as_u64().context("Port")?.to_string(),
            ..Default::default()
        };
        let start = || {
            let mut s = crate::init();
            assert!(!s.demo);
            init(&mut s, std::sync::Arc::new(|| {}), Config::default());
            s.worker = Some(Worker::empty(|| {}, None));
            s
        };
        let ready = |s: &State, id: &str| -> Result<()> {
            let stop = Instant::now() + Duration::from_secs(10);
            let server_api = s.servers.live[id].reader.as_ref().context("Missing feed")?;
            let mut attention = false;
            while Instant::now() < stop {
                if let Some(update) = server_api.take_update() {
                    attention = !update.map_err(anyhow::Error::msg)?.questions.is_empty();
                }
                if attention
                    && s.worker
                        .as_ref()
                        .unwrap()
                        .server_status(id)
                        .is_some_and(|m| {
                            m.catalog_loaded && matches!(m.connection, Connection::Online(_))
                        })
                {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            anyhow::bail!("Timed out waiting for Rex and the agent feed")
        };
        let mut s = start();
        let (verified, token) = check_server(&s, &config)?
            .recv_timeout(Duration::from_secs(15))??
            .context("No verified token")?;
        config.server_token = token.clone();
        let origin = verified.origin.clone();
        save_checked(&mut s, None, config, Style::default(), Some(verified))?;
        let id = s.servers.saved.servers[0].id.clone();
        ensure!(s.servers.live[&id].forward.as_ref().unwrap().origin == origin);
        ready(&s, &id)?;
        if let Some(state) = std::env::var_os("COLLIE_LIVE_SERVER_FIXTURE") {
            let live = s.servers.live[&id].reader.as_ref().unwrap();
            let today = live.today(|| {})?;
            today.read(1, None)?;
            let review = live.review(|| {})?;
            review.send(crate::review::Action::Watch(Some(Duration::from_secs(15))))?;
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut loaded_review = false;
            let mut loaded_today = false;
            while !loaded_review || !loaded_today || !live.workspaces_streaming() {
                for update in today.updates() {
                    let snapshot = update.result.map_err(anyhow::Error::msg)?;
                    ensure!(
                        snapshot.configured && !snapshot.days.iter().any(|d| d == "2000-01-01")
                    );
                    loaded_today = true;
                }
                for update in review.updates() {
                    if let crate::review::Update::Feed(feed) = update {
                        feed.map_err(anyhow::Error::msg)?;
                        loaded_review = true;
                    }
                }
                ensure!(
                    Instant::now() < deadline,
                    "Missing workspace subscription over embedded SSH"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            // Both HTTP intervals are 15 seconds. Only a streamed invalidation
            // can surface this external edit within the six-second deadline.
            let brief = PathBuf::from(&state).join("notes/briefs/2000-01-01.md");
            std::fs::write(brief, "# Test brief")?;
            let deadline = Instant::now() + Duration::from_secs(6);
            'changed: loop {
                for update in today.updates() {
                    if update
                        .result
                        .map_err(anyhow::Error::msg)?
                        .days
                        .iter()
                        .any(|d| d == "2000-01-01")
                    {
                        break 'changed;
                    }
                }
                ensure!(Instant::now() < deadline, "Missing streamed brief update");
                std::thread::sleep(Duration::from_millis(10));
            }
            today.hide();
            review.send(crate::review::Action::Watch(None))?;
            let status = std::process::Command::new("python3")
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", &root)
                .env("COLLIE_SERVER_STATE", state)
                .env(
                    "REX_SESSION",
                    "session:00000000-0000-0000-0000-000000000001",
                )
                .env("REX_BLOCK", "block:00000000-0000-0000-0000-000000000002")
                .args(["scripts/reference/host.py", "ask", "External change"])
                .stdout(std::process::Stdio::null())
                .status()?;
            ensure!(status.success());
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(update) = live.take_update()
                    && update
                        .map_err(anyhow::Error::msg)?
                        .questions
                        .iter()
                        .any(|q| q.body == "External change")
                {
                    break;
                }
                ensure!(Instant::now() < deadline, "Missing external hook write");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(!std::fs::read_to_string(path(&s)?)?.contains(&token));
        let file = s.servers.saved.servers[0].config.token_file.clone();
        drop(s);
        let mut restored = start();
        super::super::attach(&mut restored, &id, None)?;
        ready(&restored, &id)?;
        // The same catalog channel belongs to one Rex worker for its entire
        // lifetime. An immediate reconnect to the same socket would fail this.
        let catalog = |s: &State| s.worker.as_ref().unwrap().alert_catalog_for(&id).unwrap();
        let original = catalog(&restored);
        let mut edit = saved_config(&restored, &id)?;
        edit.server_port.clear();
        edit.token_file.clear();
        save_with_style(&mut restored, Some(&id), edit, Style::default())?;
        ensure!(
            original.same_channel(&catalog(&restored)),
            "Removing Collie Server restarted Rex"
        );
        ensure!(restored.servers.live[&id].reader.is_none());
        ensure!(restored.servers.live[&id].forward.is_none());
        ensure!(!Path::new(&file).exists());

        let mut edit = saved_config(&restored, &id)?;
        edit.server_port = spec["hq"]["port"].as_u64().unwrap().to_string();
        edit.server_token = token.clone();
        save_with_style(&mut restored, Some(&id), edit.clone(), Style::default())?;
        ready(&restored, &id)?;
        ensure!(
            original.same_channel(&catalog(&restored)),
            "Adding Collie Server restarted Rex"
        );
        let previous = saved_config(&restored, &id)?.token_file;
        let old_origin = restored.servers.live[&id]
            .forward
            .as_ref()
            .unwrap()
            .origin
            .clone();
        let (verified, _) = check_server(&restored, &edit)?
            .recv_timeout(Duration::from_secs(15))??
            .context("Missing verified replacement")?;
        restored.servers.load_error = Some("Registry unavailable".into());
        let failed = save_checked(
            &mut restored,
            Some(&id),
            edit.clone(),
            Style::default(),
            Some(verified),
        );
        ensure!(failed.is_err());
        restored.servers.load_error = None;
        ensure!(original.same_channel(&catalog(&restored)));
        ensure!(Path::new(&previous).is_file());
        ensure!(restored.servers.live[&id].forward.as_ref().unwrap().origin == old_origin);
        ensure!(std::fs::read_dir(Path::new(&previous).parent().unwrap())?.count() == 1);
        let (verified, _) = check_server(&restored, &edit)?
            .recv_timeout(Duration::from_secs(15))??
            .context("Missing verified replacement")?;
        let origin = verified.origin.clone();
        save_checked(
            &mut restored,
            Some(&id),
            edit,
            Style::default(),
            Some(verified),
        )?;
        ensure!(restored.servers.live[&id].forward.as_ref().unwrap().origin == origin);
        ready(&restored, &id)?;
        ensure!(!Path::new(&previous).exists());
        ensure!(
            original.same_channel(&catalog(&restored)),
            "Replacing a token restarted Rex"
        );
        let file = saved_config(&restored, &id)?.token_file;
        detach(&mut restored, &id);
        std::fs::remove_file(&file)?;
        connect(&mut restored, &id, None);
        assert!(restored.servers.live[&id].error.is_some());
        let worker = restored.worker.as_ref().unwrap();
        let stop = Instant::now() + Duration::from_secs(10);
        while !worker.server_status(&id).is_some_and(|m| m.catalog_loaded) {
            ensure!(Instant::now() < stop, "Token loss disconnected Rex");
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
}
