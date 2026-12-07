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
    #[serde(default)]
    pub etag: Option<String>,
    pub assets: HashMap<String, CachedReleaseAsset>,
}

#[derive(Debug, Clone, Default)]
pub struct NodeUpdateCache {
    inner: Arc<RwLock<Option<ReleaseMeta>>>,
}

#[derive(Debug, Clone, Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Clone, Deserialize)]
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

    pub async fn seed_cached_meta_for_test(&self, meta: ReleaseMeta) {
        *self.inner.write().await = Some(meta);
    }

    pub async fn refresh_if_needed(
        &self,
        config: &Config,
        force: bool,
    ) -> Result<Option<ReleaseMeta>, String> {
        let cur_cached = self.inner.read().await.clone();
        if !config.release_check_enabled {
            return Ok(cur_cached);
        }
        if !force {
            if let Some(cur) = cur_cached.as_ref() {
                if now_ms() - cur.fetched_at_ms < CACHE_TTL_MS
                    && cur.channel == config.update_channel.as_str()
                {
                    return Ok(Some(cur.clone()));
                }
            }
        }

        let prev_etag = cur_cached
            .as_ref()
            .filter(|c| c.channel == config.update_channel.as_str())
            .and_then(|c| c.etag.clone());
        let cfg = config.clone();
        let outcome =
            tokio::task::spawn_blocking(move || fetch_and_cache_latest(&cfg, prev_etag.as_deref()))
                .await
                .map_err(|e| format!("release fetch task failed: {e}"))?;

        match outcome {
            Ok(FetchOutcome::NotModified) => {
                let mut guard = self.inner.write().await;
                if let Some(ref mut meta) = *guard {
                    meta.fetched_at_ms = now_ms();
                }
                Ok(guard.clone())
            }
            Ok(FetchOutcome::Updated(fetched)) => {
                let mut guard = self.inner.write().await;
                *guard = fetched.clone();
                Ok(fetched)
            }
            Err(err) => {
                tracing::warn!(error = %err, "release check failed; keeping existing cached release metadata");
                Err(err)
            }
        }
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

enum FetchOutcome {
    NotModified,
    Updated(Option<ReleaseMeta>),
}

fn fetch_and_cache_latest(
    config: &Config,
    prev_etag: Option<&str>,
) -> Result<FetchOutcome, String> {
    let base = config.update_api_base.trim_end_matches('/');
    let url = format!("{base}/repos/{}/releases?per_page=20", config.update_repo);
    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build(),
    );
    let mut req = agent
        .get(&url)
        .header("User-Agent", "astermon-hub")
        .header("Accept", "application/vnd.github+json");
    if let Some(etag) = prev_etag {
        req = req.header("If-None-Match", etag);
    }
    let mut resp = req
        .call()
        .map_err(|e| format!("failed to query releases at {url}: {e}"))?;
    let status = resp.status().as_u16();
    if status == 304 {
        return Ok(FetchOutcome::NotModified);
    }
    if !(200..300).contains(&status) {
        return Err(format!("release endpoint returned HTTP {status}"));
    }
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("failed to read releases response: {e}"))?;
    let releases: Vec<GhRelease> =
        serde_json::from_str(&body).map_err(|e| format!("invalid releases JSON: {e}"))?;

    let best = select_best_release(&releases, config.update_channel);
    let Some((rel, latest_ver)) = best else {
        return Ok(FetchOutcome::Updated(None));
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

    Ok(FetchOutcome::Updated(Some(ReleaseMeta {
        channel: config.update_channel.as_str().to_string(),
        latest_version: latest_ver,
        tag_name: rel.tag_name,
        release_url: rel.html_url,
        fetched_at_ms: now_ms(),
        etag,
        assets: cached_assets,
    })))
}

/// Refresh release cache and publish `ops.release` only when `latest_version` changes.
pub async fn refresh_and_publish(
    state: &crate::state::AppState,
    force: bool,
) -> Result<Option<ReleaseMeta>, String> {
    let prev_ver = state
        .node_updates
        .get_cached_meta()
        .await
        .map(|m| m.latest_version);
    let res = state
        .node_updates
        .refresh_if_needed(&state.config, force)
        .await;
    if let Ok(ref meta) = res {
        let new_ver = meta.as_ref().map(|m| m.latest_version.clone());
        if new_ver != prev_ver {
            state.events.publish(
                "ops.release",
                serde_json::json!({
                    "channel": state.config.update_channel.as_str(),
                    "latestVersion": new_ver,
                }),
            );
        }
    }
    res
}

/// Background release-check loop: runs shortly after startup and every ~4 hours (jittered).
pub fn spawn_release_check_loop(state: crate::state::AppState) {
    if !state.config.release_check_enabled {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = refresh_and_publish(&state, false).await;
        loop {
            let jitter_secs = (now_ms().unsigned_abs()) % 900;
            tokio::time::sleep(Duration::from_secs(4 * 3600 + jitter_secs)).await;
            let _ = refresh_and_publish(&state, false).await;
        }
    });
}

fn select_best_release(
    releases: &[GhRelease],
    channel: UpdateChannel,
) -> Option<(GhRelease, String)> {
    type BestRelease = (GhRelease, (u64, u64, u64, u8, u64), String);
    let mut best: Option<BestRelease> = None;
    for r in releases {
        if r.draft || !r.tag_name.starts_with('v') {
            continue;
        }
        if channel == UpdateChannel::Stable && (r.prerelease || r.tag_name.contains("-rc")) {
            continue;
        }
        let Ok(parsed) = parse_release_semver(&r.tag_name) else {
            continue;
        };
        let ver = r.tag_name.trim_start_matches('v').to_string();
        if best.as_ref().is_none_or(|(_, b, _)| parsed > *b) {
            best = Some((r.clone(), parsed, ver));
        }
    }
    best.map(|(r, _, v)| (r, v))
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

fn parse_major_minor(v: &str) -> Result<(u64, u64), String> {
    let clean = v.trim().trim_start_matches('v');
    let base = clean.split('-').next().unwrap_or(clean);
    let mut parts = base.split('.');
    let maj: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid version '{v}'"))?;
    let min: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid version '{v}'"))?;
    Ok((maj, min))
}

/// Enforce protocol compatibility: a node must never be offered a version whose
/// major.minor exceeds the running hub version (the hub must be upgraded first).
pub fn check_hub_node_compatibility(hub_version: &str, target_version: &str) -> Result<(), String> {
    let hub_mm = parse_major_minor(hub_version)?;
    let tgt_mm = parse_major_minor(target_version)?;
    if tgt_mm > hub_mm {
        return Err(format!(
            "Hub {hub_version} does not support node {target_version}: upgrade the hub to >= {}.{} first",
            tgt_mm.0, tgt_mm.1
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RolloutNodeItem {
    pub node_id: String,
    pub label: String,
    pub approval_id: String,
    pub is_canary: bool,
    /// awaiting_approval | queued | downloading | staged | applying | verified | rolled_back | failed | stopped
    pub stage: String,
    pub reason: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutState {
    pub id: String,
    pub target_version: String,
    /// active | completed | stopped
    pub status: String,
    pub stop_reason: Option<String>,
    pub created_at: i64,
    pub items: Vec<RolloutNodeItem>,
}

impl RolloutState {
    /// Advance or stop the rollout when a node transitions stage.
    /// If the canary or any active node fails/rolls back, stops the rollout immediately.
    pub fn record_node_outcome(
        &mut self,
        node_id: &str,
        stage: &str,
        reason: Option<String>,
        ts: i64,
    ) {
        if let Some(item) = self.items.iter_mut().find(|i| i.node_id == node_id) {
            item.stage = stage.to_string();
            item.reason = reason.clone();
            item.updated_at = ts;
        }
        if matches!(stage, "failed" | "rolled_back" | "denied" | "expired") {
            self.status = "stopped".to_string();
            self.stop_reason = Some(
                reason.unwrap_or_else(|| format!("rollout stopped because {node_id} {stage}")),
            );
            for item in &mut self.items {
                if item.stage == "queued" || item.stage == "awaiting_approval" {
                    item.stage = "stopped".to_string();
                    item.updated_at = ts;
                }
            }
            return;
        }
        if self.items.iter().all(|i| i.stage == "verified") {
            self.status = "completed".to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_gating_refuses_newer_minor_than_hub() {
        assert!(check_hub_node_compatibility("0.10.1", "0.10.2").is_ok());
        assert!(check_hub_node_compatibility("0.10.1", "0.10.1").is_ok());
        let err = check_hub_node_compatibility("0.10.1", "0.11.0").unwrap_err();
        assert!(err.contains("upgrade the hub"), "got {err}");
        let err2 = check_hub_node_compatibility("0.10.1", "1.0.0").unwrap_err();
        assert!(err2.contains("upgrade the hub"), "got {err2}");
    }

    #[test]
    fn rollout_stops_when_canary_fails_or_rolls_back() {
        let mut r = RolloutState {
            id: "ro_1".into(),
            target_version: "0.10.2".into(),
            status: "active".into(),
            stop_reason: None,
            created_at: 100,
            items: vec![
                RolloutNodeItem {
                    node_id: "n1".into(),
                    label: "canary".into(),
                    approval_id: "a1".into(),
                    is_canary: true,
                    stage: "applying".into(),
                    reason: None,
                    updated_at: 100,
                },
                RolloutNodeItem {
                    node_id: "n2".into(),
                    label: "web-2".into(),
                    approval_id: "a2".into(),
                    is_canary: false,
                    stage: "queued".into(),
                    reason: None,
                    updated_at: 100,
                },
            ],
        };
        r.record_node_outcome("n1", "rolled_back", Some("reconnect timeout".into()), 200);
        assert_eq!(r.status, "stopped");
        assert_eq!(r.stop_reason.as_deref(), Some("reconnect timeout"));
        assert_eq!(r.items[1].stage, "stopped");
    }

    #[test]
    fn stable_channel_never_offers_rc_release() {
        let releases = vec![
            GhRelease {
                tag_name: "v0.10.2-rc1".into(),
                draft: false,
                prerelease: true,
                html_url: "https://example.invalid/rc1".into(),
                assets: vec![],
            },
            GhRelease {
                tag_name: "v0.10.2-rc2".into(),
                draft: false,
                prerelease: false,
                html_url: "https://example.invalid/rc2".into(),
                assets: vec![],
            },
            GhRelease {
                tag_name: "v0.10.1".into(),
                draft: false,
                prerelease: false,
                html_url: "https://example.invalid/0101".into(),
                assets: vec![],
            },
        ];
        let (_, stable_ver) = select_best_release(&releases, UpdateChannel::Stable).unwrap();
        assert_eq!(stable_ver, "0.10.1");
        let (_, rc_ver) = select_best_release(&releases, UpdateChannel::Rc).unwrap();
        assert_eq!(rc_ver, "0.10.2-rc2");
    }

    #[tokio::test]
    async fn mock_github_etag_304_403_and_ops_release_event() {
        use axum::{
            extract::State as AxumState,
            http::{HeaderMap, StatusCode},
            response::IntoResponse,
            routing::get,
            Router,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Clone)]
        struct MockGhState {
            mode: Arc<AtomicUsize>,
            base_url: String,
        }

        async fn releases_handler(
            AxumState(st): AxumState<MockGhState>,
            headers: HeaderMap,
        ) -> impl IntoResponse {
            let mode = st.mode.load(Ordering::SeqCst);
            let inm = headers
                .get("if-none-match")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if mode == 1 && inm == "\"etag-v1\"" {
                let mut h = HeaderMap::new();
                h.insert("connection", "close".parse().unwrap());
                return (StatusCode::NOT_MODIFIED, h, String::new());
            }
            if mode == 2 {
                let mut h = HeaderMap::new();
                h.insert("connection", "close".parse().unwrap());
                return (StatusCode::FORBIDDEN, h, "rate limit exceeded".to_string());
            }
            let (tag, etag) = if mode >= 3 {
                ("v0.10.3", "\"etag-v2\"")
            } else {
                ("v0.10.2", "\"etag-v1\"")
            };
            let mut resp_headers = HeaderMap::new();
            resp_headers.insert("etag", etag.parse().unwrap());
            resp_headers.insert("connection", "close".parse().unwrap());
            let body = serde_json::json!([{
                "tag_name": tag,
                "html_url": format!("{}/rel/{}", st.base_url, tag),
                "draft": false,
                "prerelease": false,
                "assets": [{
                    "name": "SHA256SUMS",
                    "browser_download_url": format!("{}/sums/{}", st.base_url, tag),
                }]
            }])
            .to_string();
            (StatusCode::OK, resp_headers, body)
        }

        async fn sums_handler() -> impl IntoResponse {
            let mut h = HeaderMap::new();
            h.insert("connection", "close".parse().unwrap());
            (StatusCode::OK, h, "")
        }

        async fn recv_ops_release(
            rx: &mut tokio::sync::broadcast::Receiver<crate::events::Event>,
            timeout: Duration,
        ) -> crate::events::Event {
            let deadline = tokio::time::Instant::now() + timeout;
            loop {
                let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
                assert!(!rem.is_zero(), "timed out waiting for ops.release event");
                let ev = tokio::time::timeout(rem, rx.recv())
                    .await
                    .expect("timed out waiting for ops.release event")
                    .expect("event bus closed");
                if ev.kind == "ops.release" {
                    return ev;
                }
            }
        }

        async fn assert_no_ops_release(
            rx: &mut tokio::sync::broadcast::Receiver<crate::events::Event>,
            window: Duration,
        ) {
            let deadline = tokio::time::Instant::now() + window;
            loop {
                let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
                if rem.is_zero() {
                    return;
                }
                match tokio::time::timeout(rem, rx.recv()).await {
                    Ok(Ok(ev)) => {
                        assert_ne!(
                            ev.kind, "ops.release",
                            "unexpected ops.release event during {window:?}: {ev:?}"
                        );
                    }
                    Ok(Err(_)) | Err(_) => return,
                }
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(addr.ip().is_loopback(), "mock server must bind loopback");
        let base_url = format!("http://{addr}");
        assert!(
            base_url.starts_with("http://127.0.0.1:"),
            "test update_api_base must be loopback, got {base_url}"
        );
        let mode = Arc::new(AtomicUsize::new(0));
        let mock_state = MockGhState {
            mode: mode.clone(),
            base_url: base_url.clone(),
        };
        let app = Router::new()
            .route("/repos/{owner}/{repo}/releases", get(releases_handler))
            .route("/sums/{tag}", get(sums_handler))
            .with_state(mock_state);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let temp_dir = std::env::temp_dir().join(format!(
            "astermon-gh-etag-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let cfg = crate::config::Config::from_parts(
            None,
            crate::config::FileConfig {
                data_dir: Some(temp_dir.clone()),
                update_api_base: Some(base_url),
                release_check_enabled: Some(true),
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        let state = crate::state::AppState::new(cfg).await.unwrap();
        let mut rx = state.events.subscribe();

        // 1. Initial fetch -> 200 OK with ETag "etag-v1", latest 0.10.2, emits ops.release
        let r1 = refresh_and_publish(&state, true).await.unwrap().unwrap();
        assert_eq!(r1.latest_version, "0.10.2");
        assert_eq!(r1.etag.as_deref(), Some("\"etag-v1\""));
        let ev1 = recv_ops_release(&mut rx, Duration::from_secs(5)).await;
        assert_eq!(ev1.kind, "ops.release");

        // 2. 304 Not Modified -> keeps 0.10.2, no ops.release event emitted
        mode.store(1, Ordering::SeqCst);
        let r2 = refresh_and_publish(&state, true).await.unwrap().unwrap();
        assert_eq!(r2.latest_version, "0.10.2");
        assert_no_ops_release(&mut rx, Duration::from_millis(80)).await;

        // 3. 403 rate limit -> returns Err, but keeps cached 0.10.2 intact
        mode.store(2, Ordering::SeqCst);
        assert!(refresh_and_publish(&state, true).await.is_err());
        let cached_after_403 = state.node_updates.get_cached_meta().await.unwrap();
        assert_eq!(cached_after_403.latest_version, "0.10.2");

        // 4. New release v0.10.3 -> updates cache and emits ops.release
        mode.store(3, Ordering::SeqCst);
        let r4 = refresh_and_publish(&state, true).await.unwrap().unwrap();
        assert_eq!(r4.latest_version, "0.10.3");
        let ev2 = recv_ops_release(&mut rx, Duration::from_secs(5)).await;
        assert_eq!(ev2.kind, "ops.release");

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
