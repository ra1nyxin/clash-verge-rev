use super::SubscriptionSnapshot;
use aes_gcm::{
    Aes256Gcm,
    aead::{Aead as _, KeyInit as _, Payload},
};
use anyhow::{Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::pbkdf2;
use std::num::NonZeroU32;
use zeroize::Zeroizing;

// v1: magic, 16-byte PBKDF2 salt, 12-byte GCM nonce, ciphertext + tag.
// The salt belongs to the binding, not to each upload. That permits password-free restarts.
const MAGIC: &[u8; 4] = b"CVS1";
const HEADER: usize = MAGIC.len() + 16;

pub(crate) struct SyncCredentials {
    token: Zeroizing<String>,
    salt: [u8; 16],
    key: Zeroizing<[u8; 32]>,
}

fn unpack(encoded: &str) -> Result<Vec<u8>> {
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| anyhow!("Invalid encrypted snapshot"))?;
    ensure!(
        bytes.starts_with(MAGIC) && bytes.len() >= HEADER + 12 + 16,
        "Unsupported encrypted snapshot"
    );
    Ok(bytes)
}

impl SyncCredentials {
    /// For a discovered Gist, call open before accepting this binding.
    pub(crate) fn derive(token: &str, password: &str, encrypted: Option<&str>) -> Result<Self> {
        ensure!(
            !token.trim().is_empty() && !password.is_empty(),
            "Missing synchronization credentials"
        );
        let mut salt = [0; 16];
        if let Some(encoded) = encrypted {
            salt.copy_from_slice(&unpack(encoded)?[MAGIC.len()..HEADER]);
        } else {
            getrandom::fill(&mut salt)?;
        }
        let mut key = Zeroizing::new([0; 32]);
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(600_000).unwrap_or(NonZeroU32::MAX),
            &salt,
            password.as_bytes(),
            &mut *key,
        );
        Ok(Self {
            token: Zeroizing::new(token.to_owned()),
            salt,
            key,
        })
    }

    pub(crate) fn token(&self) -> &str {
        self.token.as_str()
    }

    pub(crate) fn seal(&self, snapshot: &SubscriptionSnapshot) -> Result<String> {
        let mut envelope = MAGIC.to_vec();
        envelope.extend(self.salt);
        let data = Zeroizing::new(serde_json::to_vec(snapshot)?);
        let body = encrypt(&self.key, &envelope, &data)?;
        envelope.extend(body);
        Ok(STANDARD.encode(envelope))
    }

    pub(crate) fn open(&self, encoded: &str) -> Result<SubscriptionSnapshot> {
        let envelope = unpack(encoded)?;
        let (header, body) = envelope.split_at(HEADER);
        ensure!(header[MAGIC.len()..] == self.salt, "Snapshot binding changed");
        let data = decrypt(&self.key, header, body)?;
        let snapshot: SubscriptionSnapshot =
            serde_json::from_slice(&data).map_err(|_| anyhow!("Invalid subscription snapshot"))?;
        snapshot.validate()?;
        Ok(snapshot)
    }
}

fn encrypt(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; 12];
    getrandom::fill(&mut nonce)?;
    let cipher = Aes256Gcm::new(key.into());
    let mut body = nonce.to_vec();
    body.extend(
        cipher
            .encrypt((&nonce).into(), Payload { msg, aad })
            .map_err(|_| anyhow!("Encryption failed"))?,
    );
    Ok(body)
}

fn decrypt(key: &[u8; 32], aad: &[u8], body: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(body.len() >= 12 + 16, "Truncated encrypted data");
    let (nonce, msg) = body.split_at(12);
    let nonce: &[u8; 12] = nonce.try_into()?;
    Aes256Gcm::new(key.into())
        .decrypt(nonce.into(), Payload { msg, aad })
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("Authentication failed"))
}
pub(super) mod store;
