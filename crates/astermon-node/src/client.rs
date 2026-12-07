//! Outbound-only WebSocket client (`enroll`, challenge-response `hello`/`proof`, `heartbeat`, `action`, `revoke`).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use astermon_proto::{
    envelope::ActionEnvelope,
    protocol::{auth_challenge_message, verify_hub_pubkey_fingerprint, HubOutbound, NodeInbound},
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signer, SigningKey};
use futures::{SinkExt, StreamExt};
use tokio::time::{interval, sleep};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{error, info, warn};

use crate::{
    nonce_cache::NonceCache,
    policy::Policy,
    self_update::{verify_and_stage_tarball, write_healthy_version},
    state::{decode_hub_pubkey, NodeIdentity, NodeStateStore},
    tools::{collect_runtime_protected_ips, verify_and_execute, verify_envelope_for_node},
};

const HEARTBEAT_SECS: u64 = 15;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn normalize_ws_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let base = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        trimmed.to_string()
    };
    if base.ends_with("/api/ops/ws") {
        base
    } else {
        format!("{base}/api/ops/ws")
    }
}

pub async fn enroll(
    hub_url: &str,
    token: &str,
    store: &NodeStateStore,
) -> Result<NodeIdentity, String> {
    enroll_with_fingerprint(hub_url, token, None, store).await
}

pub async fn enroll_with_fingerprint(
    hub_url: &str,
    token: &str,
    hub_fingerprint: Option<&str>,
    store: &NodeStateStore,
) -> Result<NodeIdentity, String> {
    let ws_url = normalize_ws_url(hub_url);
    if hub_fingerprint.is_none() && ws_url.starts_with("ws://") {
        warn!("enrolling over plaintext ws:// without --hub-fingerprint; hub public key will be trusted on first use (TOFU)");
    }
    let sk = store
        .load_or_create_signing_key()
        .map_err(|e| e.to_string())?;
    let pubkey_b64 = B64.encode(sk.verifying_key().to_bytes());

    let (mut ws, _) = connect_async(&ws_url)
        .await
        .map_err(|e| format!("failed to connect to {ws_url}: {e}"))?;

    let msg = NodeInbound::Enroll {
        token: token.trim().to_string(),
        pubkey_b64,
    };
    let json = serde_json::to_string(&msg).map_err(|e| e.to_string())?;
    ws.send(Message::Text(json.into()))
        .await
        .map_err(|e| format!("failed to send enroll frame: {e}"))?;

    while let Some(frame) = ws.next().await {
        match frame {
            Ok(Message::Text(txt)) => {
                let outbound: HubOutbound =
                    serde_json::from_str(&txt).map_err(|e| format!("bad hub frame: {e}"))?;
                match outbound {
                    HubOutbound::Enrolled {
                        node_id,
                        label,
                        hub_pubkey_b64,
                    } => {
                        let _ = decode_hub_pubkey(&hub_pubkey_b64).map_err(|e| e.to_string())?;
                        if let Some(expected) = hub_fingerprint {
                            if let Err(e) = verify_hub_pubkey_fingerprint(&hub_pubkey_b64, expected)
                            {
                                let _ = ws.close(None).await;
                                return Err(e);
                            }
                        }
                        let identity = NodeIdentity {
                            node_id,
                            label,
                            hub_url: ws_url,
                            hub_pubkey_b64,
                        };
                        store.save_identity(&identity).map_err(|e| e.to_string())?;
                        let _ = ws.close(None).await;
                        return Ok(identity);
                    }
                    HubOutbound::Error { code, message } => {
                        return Err(format!("hub rejected enrollment ({code}): {message}"));
                    }
                    _ => {}
                }
            }
            Ok(Message::Close(_)) => return Err("hub closed connection during enroll".to_string()),
            Err(e) => return Err(format!("ws error during enroll: {e}")),
            _ => {}
        }
    }
    Err("hub connection ended before enrollment completed".to_string())
}

pub async fn run_daemon(
    store: &NodeStateStore,
    policy_path: &std::path::Path,
) -> Result<(), String> {
    // Fail-closed if policy.toml is missing or invalid.
    let policy = Policy::load(policy_path).map_err(|e| format!("policy load failed: {e}"))?;
    let mut backoff_secs = 1u64;

    loop {
        if !store.is_enrolled() {
            return Err("node is not enrolled (identity/key missing); stopping".to_string());
        }
        let identity = store.load_identity().map_err(|e| e.to_string())?;
        let sk = store.load_signing_key().map_err(|e| e.to_string())?;

        match run_single_session(&identity, &sk, store, &policy).await {
            SessionOutcome::Revoked(reason) => {
                warn!("node revoked by hub: {reason}");
                store.clear_on_revoke().map_err(|e| e.to_string())?;
                return Ok(());
            }
            SessionOutcome::Disconnected(reason) => {
                warn!("disconnected from hub ({reason}); reconnecting in {backoff_secs}s");
                sleep(Duration::from_secs(backoff_secs)).await;
                backoff_secs = (backoff_secs * 2).min(30);
            }
        }
    }
}

enum SessionOutcome {
    Revoked(String),
    Disconnected(String),
}

async fn run_single_session(
    identity: &NodeIdentity,
    sk: &SigningKey,
    store: &NodeStateStore,
    policy: &Policy,
) -> SessionOutcome {
    let hub_vk = match decode_hub_pubkey(&identity.hub_pubkey_b64) {
        Ok(vk) => vk,
        Err(e) => return SessionOutcome::Disconnected(format!("bad pinned hub pubkey: {e}")),
    };

    let (mut ws, _) = match connect_async(&identity.hub_url).await {
        Ok(conn) => conn,
        Err(e) => return SessionOutcome::Disconnected(format!("connect error: {e}")),
    };

    let hello = NodeInbound::Hello {
        node_id: identity.node_id.clone(),
        agent_version: env!("CARGO_PKG_VERSION").to_string(),
        supported_tools: policy.allowed_tools_list(),
    };
    if let Err(e) = send_json(&mut ws, &hello).await {
        return SessionOutcome::Disconnected(format!("send hello failed: {e}"));
    }

    // Wait for Challenge -> send Proof -> wait for Authenticated
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(txt))) => {
                let outbound: HubOutbound = match serde_json::from_str(&txt) {
                    Ok(v) => v,
                    Err(e) => return SessionOutcome::Disconnected(format!("bad frame: {e}")),
                };
                match outbound {
                    HubOutbound::Challenge {
                        nonce,
                        hub_pubkey_b64,
                    } => {
                        if hub_pubkey_b64 != identity.hub_pubkey_b64 {
                            return SessionOutcome::Disconnected(
                                "hub_pubkey_b64 mismatch against pinned identity".to_string(),
                            );
                        }
                        let msg = auth_challenge_message(&identity.node_id, &nonce);
                        let sig = sk.sign(msg.as_bytes());
                        let proof = NodeInbound::Proof {
                            node_id: identity.node_id.clone(),
                            nonce,
                            signature_b64: B64.encode(sig.to_bytes()),
                        };
                        if let Err(e) = send_json(&mut ws, &proof).await {
                            return SessionOutcome::Disconnected(format!("send proof failed: {e}"));
                        }
                    }
                    HubOutbound::Authenticated { .. } => {
                        info!(node_id = %identity.node_id, "authenticated to hub");
                        if let Err(e) = write_healthy_version(store, env!("CARGO_PKG_VERSION")) {
                            warn!("failed to write healthy-version marker: {e}");
                        }
                        break;
                    }
                    HubOutbound::Revoke { reason } => {
                        return SessionOutcome::Revoked(reason);
                    }
                    HubOutbound::Error { code, message } => {
                        if code == "revoked" {
                            return SessionOutcome::Revoked(message);
                        }
                        return SessionOutcome::Disconnected(format!(
                            "hub error {code}: {message}"
                        ));
                    }
                    _ => {}
                }
            }
            Some(Ok(Message::Close(_))) | None => {
                return SessionOutcome::Disconnected("closed during auth".to_string())
            }
            Some(Err(e)) => return SessionOutcome::Disconnected(format!("ws error: {e}")),
            _ => {}
        }
    }

    let mut nonces = NonceCache::new();
    let protected_ips = collect_runtime_protected_ips(Some(&identity.hub_url));
    let mut collector = crate::collectors::CollectorState::new();
    let mut hb = interval(Duration::from_secs(HEARTBEAT_SECS));
    hb.tick().await;

    loop {
        tokio::select! {
            _ = hb.tick() => {
                let metrics = collector.collect_heartbeat_metrics(&policy.status_services_list());
                let ping = NodeInbound::Heartbeat { ts: Some(now_ms()), metrics: Some(Box::new(metrics)) };
                if let Err(e) = send_json(&mut ws, &ping).await {
                    return SessionOutcome::Disconnected(format!("heartbeat send failed: {e}"));
                }
            }
            frame = ws.next() => {
                match frame {
                    Some(Ok(Message::Text(txt))) => {
                        let outbound: HubOutbound = match serde_json::from_str(&txt) {
                            Ok(v) => v,
                            Err(e) => {
                                error!("ignoring malformed hub frame: {e}");
                                continue;
                            }
                        };
                        match outbound {
                            HubOutbound::Action { envelope } => {
                                let res = match serde_json::from_value::<ActionEnvelope>(envelope) {
                                    Ok(env) if env.tool == "node.self_update" => {
                                        handle_self_update_action(
                                            &mut ws,
                                            &env,
                                            &hub_vk,
                                            &identity.node_id,
                                            policy,
                                            &mut nonces,
                                            store,
                                        )
                                        .await
                                    }
                                    Ok(env) => {
                                        verify_and_execute(
                                            &env,
                                            &hub_vk,
                                            &identity.node_id,
                                            policy,
                                            &mut nonces,
                                            now_ms(),
                                            &protected_ips,
                                        )
                                        .await
                                    }
                                    Err(e) => astermon_proto::protocol::ActionResultPayload {
                                        action_id: String::new(),
                                        ok: false,
                                        exit_code: None,
                                        stdout: None,
                                        stderr: None,
                                        data: None,
                                        error: Some(format!("invalid ActionEnvelope JSON: {e}")),
                                        duration_ms: None,
                                    },
                                };
                                let inbound = NodeInbound::Result {
                                    action_id: res.action_id,
                                    ok: res.ok,
                                    exit_code: res.exit_code,
                                    stdout: res.stdout,
                                    stderr: res.stderr,
                                    data: res.data,
                                    error: res.error,
                                    duration_ms: res.duration_ms,
                                };
                                if let Err(e) = send_json(&mut ws, &inbound).await {
                                    return SessionOutcome::Disconnected(format!("result send failed: {e}"));
                                }
                            }
                            HubOutbound::Revoke { reason } => {
                                return SessionOutcome::Revoked(reason);
                            }
                            HubOutbound::HeartbeatAck { .. } => {}
                            HubOutbound::Error { code, message } => {
                                warn!(%code, %message, "hub error frame");
                                if code == "revoked" {
                                    return SessionOutcome::Revoked(message);
                                }
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        let _ = ws.send(Message::Pong(p)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        return SessionOutcome::Disconnected("connection closed by hub".to_string());
                    }
                    Some(Err(e)) => {
                        return SessionOutcome::Disconnected(format!("ws read error: {e}"));
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn handle_self_update_action<S>(
    ws: &mut S,
    env: &ActionEnvelope,
    hub_vk: &ed25519_dalek::VerifyingKey,
    expected_node_id: &str,
    policy: &Policy,
    nonces: &mut NonceCache,
    store: &NodeStateStore,
) -> astermon_proto::protocol::ActionResultPayload
where
    S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let started = std::time::Instant::now();
    let mk_err = |msg: String| astermon_proto::protocol::ActionResultPayload {
        action_id: env.action_id.clone(),
        ok: false,
        exit_code: Some(1),
        stdout: None,
        stderr: None,
        data: None,
        error: Some(msg),
        duration_ms: Some(started.elapsed().as_millis() as u64),
    };

    if let Err(reason) =
        verify_envelope_for_node(env, hub_vk, expected_node_id, policy, nonces, now_ms())
    {
        return mk_err(reason);
    }

    if !crate::self_update::is_self_update_helper_ready() {
        return mk_err(
            "self-update helper and systemd units are not installed or astermon-node-update.path is inactive (run install-node.sh --enable-self-update-only)".to_string(),
        );
    }

    let version = env
        .args
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let expected_sha256 = env
        .args
        .get("sha256")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let running_version = env!("CARGO_PKG_VERSION");
    match astermon_proto::protocol::is_semver_newer(&version, running_version) {
        Ok(true) => {}
        Ok(false) => {
            return mk_err(format!(
                "refusing update: target version '{version}' is not newer than running '{running_version}'"
            ));
        }
        Err(e) => return mk_err(e),
    }

    let arch = std::env::consts::ARCH.to_string();
    if let Err(e) = send_json(
        ws,
        &NodeInbound::RequestUpdateTarball {
            action_id: env.action_id.clone(),
            version: version.clone(),
            arch: arch.clone(),
        },
    )
    .await
    {
        return mk_err(format!("failed to request update tarball: {e}"));
    }

    let mut chunks: Vec<Option<Vec<u8>>> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let frame = match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(f) => f,
            Err(_) => return mk_err("timed out receiving update tarball from hub".to_string()),
        };
        match frame {
            Some(Ok(Message::Text(txt))) => {
                let outbound: HubOutbound = match serde_json::from_str(&txt) {
                    Ok(v) => v,
                    Err(e) => return mk_err(format!("bad frame while receiving update: {e}")),
                };
                match outbound {
                    HubOutbound::UpdateTarballChunk {
                        action_id,
                        index,
                        total_chunks,
                        data_b64,
                        ..
                    } if action_id == env.action_id => {
                        if total_chunks == 0 || total_chunks > 1024 {
                            return mk_err("invalid update chunk count".to_string());
                        }
                        if chunks.is_empty() {
                            chunks.resize(total_chunks as usize, None);
                        }
                        let idx = index as usize;
                        if idx >= chunks.len() {
                            return mk_err("update chunk index out of range".to_string());
                        }
                        let bytes = match B64.decode(data_b64.as_bytes()) {
                            Ok(b) => b,
                            Err(e) => return mk_err(format!("invalid update chunk base64: {e}")),
                        };
                        chunks[idx] = Some(bytes);
                        if chunks.iter().all(|c| c.is_some()) {
                            break;
                        }
                    }
                    HubOutbound::UpdateTarballError { action_id, message }
                        if action_id == env.action_id =>
                    {
                        return mk_err(message);
                    }
                    HubOutbound::HeartbeatAck { .. } => {}
                    HubOutbound::Revoke { reason } => {
                        return mk_err(format!("revoked during update: {reason}"));
                    }
                    _ => {}
                }
            }
            Some(Ok(Message::Close(_))) | None => {
                return mk_err("hub closed connection while downloading update".to_string());
            }
            Some(Err(e)) => return mk_err(format!("ws error while downloading update: {e}")),
            _ => {}
        }
    }

    let mut tarball = Vec::new();
    for c in chunks.into_iter().flatten() {
        tarball.extend_from_slice(&c);
    }

    match verify_and_stage_tarball(
        store,
        &version,
        &expected_sha256,
        &arch,
        running_version,
        &tarball,
        now_ms(),
    ) {
        Ok(pending) => astermon_proto::protocol::ActionResultPayload {
            action_id: env.action_id.clone(),
            ok: true,
            exit_code: Some(0),
            stdout: Some(format!(
                "staged astermon-node {} (sha256:{})",
                pending.version, pending.sha256
            )),
            stderr: None,
            data: Some(serde_json::json!({
                "staged": true,
                "version": pending.version,
                "sha256": pending.sha256,
            })),
            error: None,
            duration_ms: Some(started.elapsed().as_millis() as u64),
        },
        Err(e) => mk_err(e),
    }
}

async fn send_json<S>(ws: &mut S, msg: &NodeInbound) -> Result<(), String>
where
    S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let raw = serde_json::to_string(msg).map_err(|e| e.to_string())?;
    ws.send(Message::Text(raw.into()))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use astermon_proto::envelope::build_signed_envelope;
    use ed25519_dalek::SigningKey;

    #[tokio::test]
    async fn self_update_fails_clearly_when_policy_enabled_but_helper_units_missing() {
        let base = std::env::temp_dir().join(format!("astermon-client-su-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let policy_path = base.join("policy.toml");
        std::fs::write(&policy_path, "allow_self_update = true\n").unwrap();
        let policy = Policy::load(&policy_path).unwrap();
        assert!(policy.allow_self_update);
        assert!(policy.allows_tool("node.self_update"));

        let store = NodeStateStore::new(&base);
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let hub_vk = sk.verifying_key();

        let now = now_ms();
        let env = build_signed_envelope(
            &sk,
            "act_selfupd_1",
            "node_test",
            "node.self_update",
            1,
            serde_json::json!({ "version": "99.99.0", "sha256": "a".repeat(64) }),
            "nonce_1",
            now,
            now + 60_000,
            Some("apr_1"),
        );

        let (a, _b) = tokio::io::duplex(1024);
        let mut ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
            a,
            tokio_tungstenite::tungstenite::protocol::Role::Client,
            None,
        )
        .await;
        let mut nonces = NonceCache::new();

        unsafe {
            std::env::set_var("ASTERMON_NODE_SELF_UPDATE_HELPER_READY", "0");
        }
        let res = handle_self_update_action(
            &mut ws,
            &env,
            &hub_vk,
            "node_test",
            &policy,
            &mut nonces,
            &store,
        )
        .await;
        unsafe {
            std::env::remove_var("ASTERMON_NODE_SELF_UPDATE_HELPER_READY");
        }
        let _ = std::fs::remove_dir_all(&base);

        assert!(!res.ok);
        let err = res.error.unwrap_or_default();
        assert!(
            err.contains("self-update helper and systemd units are not installed"),
            "unexpected error: {err}"
        );
    }
}
