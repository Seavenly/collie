//! Android lifecycle and device key storage.
use anyhow::{Context, Result};
use russh::keys::{Algorithm, PrivateKey};

static PRIVATE_DIRECTORY: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub(crate) fn private_directory() -> Option<&'static std::path::Path> {
    PRIVATE_DIRECTORY.get().map(std::path::PathBuf::as_path)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_setPrivateDirectory(
    mut env: jni::JNIEnv<'_>,
    activity: jni::objects::JObject<'_>,
    path: jni::objects::JString<'_>,
) {
    if let Ok(path) = env.get_string(&path) {
        let directory: String = path.into();
        let _ = PRIVATE_DIRECTORY.set(directory.into());
    }
    #[cfg(collie_webview)]
    let _ = crate::android_host::install(&mut env, &activity);
    #[cfg(not(collie_webview))]
    let _ = activity;
}

pub(super) fn load_android_key() -> Result<PrivateKey> {
    let directory = private_directory().context("Missing Android private storage")?;
    let file = crate::android_credentials::Credential::new(directory, "rex-ssh-key");
    let decode = |bytes: &[u8]| {
        Ok(russh::keys::decode_secret_key(
            std::str::from_utf8(bytes)?,
            None,
        )?)
    };
    if let Some(key) = file.load(decode)? {
        return Ok(key);
    }
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let encoded = key.to_openssh(russh::keys::ssh_key::LineEnding::LF)?;
    if file.create(encoded.as_bytes())? {
        Ok(key)
    } else {
        file.load(decode)?
            .context("The phone's SSH key disappeared")
    }
}
