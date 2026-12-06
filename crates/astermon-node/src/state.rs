//! Persistent node identity and Ed25519 keypair (`0600`).

use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{SigningKey, VerifyingKey};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StateError {
    #[error("state I/O error at {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid node identity JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid key material: {0}")]
    InvalidKey(String),
    #[error("node is not enrolled (missing {0})")]
    NotEnrolled(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeIdentity {
    pub node_id: String,
    pub label: String,
    pub hub_url: String,
    pub hub_pubkey_b64: String,
}

#[derive(Debug, Clone)]
pub struct NodeStateStore {
    dir: PathBuf,
}

impl NodeStateStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn state_dir(&self) -> &Path {
        &self.dir
    }

    pub fn key_path(&self) -> PathBuf {
        self.dir.join("node.key")
    }

    pub fn identity_path(&self) -> PathBuf {
        self.dir.join("identity.json")
    }

    pub fn ensure_dir(&self) -> Result<(), StateError> {
        fs::create_dir_all(&self.dir).map_err(|source| StateError::Io {
            path: self.dir.display().to_string(),
            source,
        })?;
        let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        Ok(())
    }

    pub fn load_or_create_signing_key(&self) -> Result<SigningKey, StateError> {
        self.ensure_dir()?;
        let path = self.key_path();
        if path.exists() {
            let raw = fs::read_to_string(&path).map_err(|source| StateError::Io {
                path: path.display().to_string(),
                source,
            })?;
            let bytes = B64
                .decode(raw.trim().as_bytes())
                .map_err(|e| StateError::InvalidKey(e.to_string()))?;
            let arr: [u8; 32] = bytes
                .try_into()
                .map_err(|_| StateError::InvalidKey("expected 32-byte key".to_string()))?;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            return Ok(SigningKey::from_bytes(&arr));
        }

        let mut secret = [0u8; 32];
        rand::rng().fill_bytes(&mut secret);
        let sk = SigningKey::from_bytes(&secret);
        let encoded = B64.encode(sk.to_bytes());
        write_secret_file(&path, encoded.as_bytes())?;
        Ok(sk)
    }

    pub fn load_signing_key(&self) -> Result<SigningKey, StateError> {
        let path = self.key_path();
        if !path.exists() {
            return Err(StateError::NotEnrolled(path.display().to_string()));
        }
        let raw = fs::read_to_string(&path).map_err(|source| StateError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let bytes = B64
            .decode(raw.trim().as_bytes())
            .map_err(|e| StateError::InvalidKey(e.to_string()))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| StateError::InvalidKey("expected 32-byte key".to_string()))?;
        Ok(SigningKey::from_bytes(&arr))
    }

    pub fn save_identity(&self, id: &NodeIdentity) -> Result<(), StateError> {
        self.ensure_dir()?;
        let data = serde_json::to_vec_pretty(id)?;
        write_secret_file(&self.identity_path(), &data)
    }

    pub fn load_identity(&self) -> Result<NodeIdentity, StateError> {
        let path = self.identity_path();
        if !path.exists() {
            return Err(StateError::NotEnrolled(path.display().to_string()));
        }
        let raw = fs::read(&path).map_err(|source| StateError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub fn is_enrolled(&self) -> bool {
        self.identity_path().exists() && self.key_path().exists()
    }

    /// Removes enrollment state on hub revocation so the daemon will not reconnect until re-enrolled.
    pub fn clear_on_revoke(&self) -> Result<(), StateError> {
        for path in [self.identity_path(), self.key_path()] {
            if path.exists() {
                fs::remove_file(&path).map_err(|source| StateError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
            }
        }
        Ok(())
    }
}

pub fn decode_hub_pubkey(b64: &str) -> Result<VerifyingKey, StateError> {
    let bytes = B64
        .decode(b64.trim().as_bytes())
        .map_err(|e| StateError::InvalidKey(e.to_string()))?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| StateError::InvalidKey("expected 32-byte hub pubkey".to_string()))?;
    VerifyingKey::from_bytes(&arr).map_err(|e| StateError::InvalidKey(e.to_string()))
}

fn write_secret_file(path: &Path, content: &[u8]) -> Result<(), StateError> {
    let tmp = path.with_extension("tmp");
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|source| StateError::Io {
            path: tmp.display().to_string(),
            source,
        })?;
    f.write_all(content).map_err(|source| StateError::Io {
        path: tmp.display().to_string(),
        source,
    })?;
    f.sync_all().map_err(|source| StateError::Io {
        path: tmp.display().to_string(),
        source,
    })?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).map_err(|source| {
        StateError::Io {
            path: tmp.display().to_string(),
            source,
        }
    })?;
    fs::rename(&tmp, path).map_err(|source| StateError::Io {
        path: path.display().to_string(),
        source,
    })?;
    Ok(())
}
