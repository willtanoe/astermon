//! Hub-side node release discovery, SHA-256 verification, and tarball cache.
//!
//! Nodes never contact GitHub directly: the hub polls tagged GitHub Releases
//! (respecting `update_channel`: `stable` or `rc`), verifies `SHA256SUMS`,
//! caches verified tarballs under `<data_dir>/node-updates/`, and streams them
//! to authenticated nodes only after an approved `node.self_update` action.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use astermon_proto::protocol::parse_release_semver;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

use crate::{
    config::{Config, UpdateChannel},
    db::now_ms,
};

const CACHE_TTL_MS: i64 = 5 * 60 * 1000;
const SUPPORTED_ARCHES: [&str; 2] = ["x86_64", "aarch64"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedReleaseAsset {
    pub filename: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseMeta {
    pub channel: String,
    pub latest_version: String,
    pub tag_name: String,
    pub release_url: String,
    pub fetched_at_ms: i64,
    pub assets: HashMap<String, CachedReleaseAsset>,
}

#[derive(Debug, Clone, Default)]
pub struct NodeUpdateCache {
    inner: Arc<RwLock<Option<ReleaseMeta>>>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

impl NodeUpdateCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn get_cached_meta(&self) -> Option<ReleaseMeta> {
        self.inner.read().await.clone()
    }

    pub async fn refresh_if_needed(
        &self,
        config: &Config,
        force: bool,
    ) -> Result<Option<ReleaseMeta>, String> {
        if !force {
            if let Some(cur) = self.inner.read().await.clone() {
                if now_ms() - cur.fetched_at_ms < CACHE_TTL_MS
                    && cur.channel == config.update_channel.as_str()
                {
                    return Ok(Some(cur));
                }
            }
        }

        let cfg = config.clone();
        let fetched = tokio::task::spawn_blocking(move || fetch_and_cache_latest(&cfg))
            .await
            .map_err(|e| format!("release fetch task failed: {e}"))??;

        let mut guard = self.inner.write().await;
        *guard = fetched.clone();
        Ok(fetched)
    }

    pub fn load_verified_tarball(
        config: &Config,
        version: &str,
        arch: &str,
    ) -> Result<(String, Vec<u8>), String> {
        let _ = parse_release_semver(version)?;
        let clean_ver = version.trim().strip_prefix('v').unwrap_or(version.trim());
        if !SUPPORTED_ARCHES.contains(&arch) {
            return Err(format!("unsupported node architecture '{arch}'"));
        }
        let rel_dir = config.node_updates_dir().join(clean_ver);
        let sums_path = rel_dir.join("SHA256SUMS");
        let sums_txt = fs::read_to_string(&sums_path)
            .map_err(|e| format!("missing cached SHA256SUMS for {clean_ver}: {e}"))?;
        let sums = parse_sha256sums(&sums_txt);
        let filename = format!("astermon-node-{clean_ver}-linux-{arch}.tar.gz");
        let expected_sha = sums
            .get(&filename)
            .ok_or_else(|| format!("SHA256SUMS missing entry for {filename}"))?
            .clone();
        let pkg_path = rel_dir.join(&filename);
        let bytes =
            fs::read(&pkg_path).map_err(|e| format!("missing cached tarball {filename}: {e}"))?;
        let actual_sha = sha256_hex(&bytes);
        if actual_sha != expected_sha {
            return Err(format!(
                "cached tarball checksum mismatch for {filename}: expected {expected_sha}, got {actual_sha}"
            ));
        }
        Ok((expected_sha, bytes))
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

pub fn parse_sha256sums(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(hex) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let clean_name = name.trim_start_matches('*');
        if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            map.insert(clean_name.to_string(), hex.to_ascii_lowercase());
        }
    }
    map
}

fn fetch_and_cache_latest(config: &Config) -> Result<Option<ReleaseMeta>, String> {
    let base = config.update_api_base.trim_end_matches('/');
    let url = format!("{base}/repos/{}/releases?per_page=20", config.update_repo);
    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .build(),
    );
    let mut resp = agent
        .get(&url)
        .header("User-Agent", "astermon-hub")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("failed to query releases at {url}: {e}"))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("failed to read releases response: {e}"))?;
    let releases: Vec<GhRelease> =
        serde_json::from_str(&body).map_err(|e| format!("invalid releases JSON: {e}"))?;

    type BestRelease = (GhRelease, (u64, u64, u64, u8, u64), String);
    let mut best: Option<BestRelease> = None;
    for r in releases {
        if r.draft {
            continue;
        }
        if !r.tag_name.starts_with('v') {
            continue;
        }
        if config.update_channel == UpdateChannel::Stable
            && (r.prerelease || r.tag_name.contains("-rc"))
        {
            continue;
        }
        let Ok(parsed) = parse_release_semver(&r.tag_name) else {
            continue;
        };
        let ver = r.tag_name.trim_start_matches('v').to_string();
        if best.as_ref().is_none_or(|(_, b, _)| parsed > *b) {
            best = Some((r, parsed, ver));
        }
    }

    let Some((rel, _, latest_ver)) = best else {
        return Ok(None);
    };

    let sums_asset = rel
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS")
        .ok_or_else(|| format!("release {} is missing SHA256SUMS", rel.tag_name))?;
    let sums_bytes = download_bytes(&agent, &sums_asset.browser_download_url)?;
    let sums_txt =
        String::from_utf8(sums_bytes).map_err(|e| format!("SHA256SUMS is not UTF-8: {e}"))?;
    let sums = parse_sha256sums(&sums_txt);

    let rel_dir = config.node_updates_dir().join(&latest_ver);
    fs::create_dir_all(&rel_dir)
        .map_err(|e| format!("cannot create {}: {e}", rel_dir.display()))?;
    atomic_write(&rel_dir.join("SHA256SUMS"), sums_txt.as_bytes())?;

    let mut cached_assets = HashMap::new();
    for arch in SUPPORTED_ARCHES {
        let filename = format!("astermon-node-{latest_ver}-linux-{arch}.tar.gz");
        let Some(asset) = rel.assets.iter().find(|a| a.name == filename) else {
            continue;
        };
        let expected_sha = sums
            .get(&filename)
            .ok_or_else(|| format!("SHA256SUMS missing {filename}"))?
            .clone();
        let pkg_path = rel_dir.join(&filename);
        let bytes = if pkg_path.exists() {
            let existing = fs::read(&pkg_path)
                .map_err(|e| format!("failed to read cached {filename}: {e}"))?;
            if sha256_hex(&existing) == expected_sha {
                existing
            } else {
                let fresh = download_bytes(&agent, &asset.browser_download_url)?;
                verify_and_store(&pkg_path, &filename, &expected_sha, &fresh)?;
                fresh
            }
        } else {
            let fresh = download_bytes(&agent, &asset.browser_download_url)?;
            verify_and_store(&pkg_path, &filename, &expected_sha, &fresh)?;
            fresh
        };
        cached_assets.insert(
            arch.to_string(),
            CachedReleaseAsset {
                filename,
                sha256: expected_sha,
                size_bytes: bytes.len() as u64,
            },
        );
    }

    Ok(Some(ReleaseMeta {
        channel: config.update_channel.as_str().to_string(),
        latest_version: latest_ver,
        tag_name: rel.tag_name,
        release_url: rel.html_url,
        fetched_at_ms: now_ms(),
        assets: cached_assets,
    }))
}

fn download_bytes(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent
        .get(url)
        .header("User-Agent", "astermon-hub")
        .call()
        .map_err(|e| format!("download failed for {url}: {e}"))?;
    resp.body_mut()
        .read_to_vec()
        .map_err(|e| format!("read failed for {url}: {e}"))
}

fn verify_and_store(
    dest: &Path,
    filename: &str,
    expected_sha: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let actual_sha = sha256_hex(bytes);
    if actual_sha != expected_sha {
        return Err(format!(
            "checksum mismatch for {filename}: expected {expected_sha}, got {actual_sha}"
        ));
    }
    atomic_write(dest, bytes)
}

fn atomic_write(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = PathBuf::from(format!("{}.tmp.{}", dest.display(), std::process::id()));
    fs::write(&tmp, bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, dest).map_err(|e| format!("rename {}: {e}", dest.display()))?;
    Ok(())
}
