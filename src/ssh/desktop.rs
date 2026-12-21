//! The desktop identity belongs to this Collie installation. Never silently
//! replace an unreadable key or race a second window into using a different key.
use super::*;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
};

impl Identity {
    pub(crate) fn desktop(directory: &Path) -> Result<Self> {
        let path = directory.join("device_ed25519");
        let load = || -> Result<Self> {
            let info = path.symlink_metadata()?;
            ensure!(
                info.is_file() && info.len() <= 8192,
                "Invalid Collie SSH key file"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    info.permissions().mode() & 0o077 == 0,
                    "Collie SSH key must be private"
                );
            }
            let key = russh::keys::decode_secret_key(&fs::read_to_string(&path)?, None)
                .context("Cannot decode the saved Collie SSH key")?;
            ensure!(
                key.algorithm() == Algorithm::Ed25519,
                "Expected an Ed25519 device key"
            );
            Ok(Self(Arc::new(key)))
        };
        match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return load(),
        }
        fs::create_dir_all(directory)?;
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        let encoded = key.to_openssh(russh::keys::ssh_key::LineEnding::LF)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(encoded.as_bytes())?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(&path) {
            Ok(_) => Ok(Self(Arc::new(key))),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => load(),
            Err(e) => Err(e.error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_first_launch_and_restart_keep_one_device_key() -> Result<()> {
        let home = tempfile::tempdir()?;
        let key = std::thread::scope(|scope| -> Result<String> {
            let first = scope.spawn(|| Identity::desktop(home.path())?.public_key());
            let second = Identity::desktop(home.path())?.public_key()?;
            assert_eq!(first.join().unwrap()?, second);
            Ok(second)
        })?;
        assert_eq!(Identity::desktop(home.path())?.public_key()?, key);
        assert_ne!(
            Identity::desktop(&home.path().join("other"))?.public_key()?,
            key
        );
        let path = home.path().join("device_ed25519");
        fs::write(&path, "unreadable")?;
        assert!(Identity::desktop(home.path()).is_err());
        assert_eq!(fs::read_to_string(path)?, "unreadable");
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn refuses_symlinks_and_public_permissions() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let home = tempfile::tempdir()?;
        Identity::desktop(home.path())?;
        let path = home.path().join("device_ed25519");
        let other = home.path().join("other");
        fs::create_dir(&other)?;
        symlink(&path, other.join("device_ed25519"))?;
        assert!(Identity::desktop(&other).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(Identity::desktop(home.path()).is_err());
        Ok(())
    }
}
