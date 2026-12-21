use super::{Device, TTL};
use anyhow::{Context, Result, ensure};
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub fn message(device: &Device, id: &str, mut fields: Value, at: i64) -> Result<Value> {
    // Bound the cleartext before nonce, authentication tag and base64
    // expansion. Preserve the legacy title for phones without rich alerts.
    let object = fields.as_object_mut().context("Expected push fields")?;
    for key in ["prompt", "reply"] {
        if serde_json::to_vec(&object)?.len() > 2500 {
            object.remove(key);
        }
    }
    fields["id"] = id.into();
    fields["at"] = at.into();
    let mut payload = serde_json::to_vec(&fields)?;
    ensure!(payload.len() <= 2730, "Push payload too large");
    let key = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, device.secret.as_ref())
            .ok()
            .context("Invalid push key")?,
    );
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce)?;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(device.binding.as_bytes()),
        &mut payload,
    )
    .ok()
    .context("Could not seal push")?;
    let mut sealed = nonce.to_vec();
    sealed.extend(payload);
    Ok(
        json!({"message":{"token":device.token,"android":{"priority":"HIGH","ttl":format!("{TTL}s")},
        "data":{"binding":device.binding,"sealed":STANDARD.encode(sealed)}}}),
    )
}
