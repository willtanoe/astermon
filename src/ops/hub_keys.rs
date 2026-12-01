//! Persistent Ed25519 signing keypair for the Hub.
//!
//! Stored at `<data_dir>/ops_hub.key` with mode `0600` on Unix. Used to sign
//! `ActionEnvelope` payloads dispatched to nodes and to identify the Hub during
//! node WebSocket enrollment/authentication.

use std::path::Path;

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use rand::RngCore;

#[derive(Clone)]
pub struct HubKeys {
    signing: SigningKey,
}

impl std::fmt::Debug for HubKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HubKeys")
            .field("pubkey_b64", &self.pubkey_b64())
            .finish()
    }
}

impl HubKeys {
    /// Load an existing Hub Ed25519 key from `path` or generate and persist a new one (mode 0600).
    pub fn load_or_create(path: &Path) -> std::io::Result<Self> {
        if path.exists() {
            let raw = std::fs::read_to_string(path)?;
            let decoded = B64
                .decode(raw.trim().as_bytes())
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            let seed: [u8; 32] = decoded.try_into().map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "ops_hub.key must decode to 32 bytes",
                )
            })?;
            return Ok(Self {
                signing: SigningKey::from_bytes(&seed),
            });
        }

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut seed = [0u8; 32];
        rand::rng().fill_bytes(&mut seed);
        let encoded = B64.encode(seed);

        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            file.write_all(encoded.as_bytes())?;
            file.write_all(b"\n")?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(path, format!("{encoded}\n"))?;
        }

        Ok(Self {
            signing: SigningKey::from_bytes(&seed),
        })
    }

    /// Generate an ephemeral in-memory Hub keypair (for unit tests).
    pub fn ephemeral() -> Self {
        let mut seed = [0u8; 32];
        rand::rng().fill_bytes(&mut seed);
        Self {
            signing: SigningKey::from_bytes(&seed),
        }
    }

    pub fn signing_key(&self) -> &SigningKey {
        &self.signing
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.signing.verifying_key()
    }

    pub fn pubkey_b64(&self) -> String {
        B64.encode(self.signing.verifying_key().to_bytes())
    }

    pub fn sign_b64(&self, data: &[u8]) -> String {
        let sig = self.signing.sign(data);
        B64.encode(sig.to_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier};

    #[test]
    fn hub_key_persists_with_0600_and_signs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ops_hub.key");

        let k1 = HubKeys::load_or_create(&path).unwrap();
        let k2 = HubKeys::load_or_create(&path).unwrap();
        assert_eq!(k1.pubkey_b64(), k2.pubkey_b64());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let msg = b"astermon-test";
        let sig_b64 = k1.sign_b64(msg);
        let sig_bytes = B64.decode(sig_b64).unwrap();
        let sig = Signature::from_slice(&sig_bytes).unwrap();
        k2.verifying_key().verify(msg, &sig).unwrap();
    }
}
