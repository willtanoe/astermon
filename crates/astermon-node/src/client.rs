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
    state::{decode_hub_pubkey, NodeIdentity, NodeStateStore},
    tools::{collect_runtime_protected_ips, verify_and_execute},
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
    _store: &NodeStateStore,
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
    let mut hb = interval(Duration::from_secs(HEARTBEAT_SECS));
    hb.tick().await;

    loop {
        tokio::select! {
            _ = hb.tick() => {
                let ping = NodeInbound::Heartbeat { ts: Some(now_ms()) };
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

async fn send_json<S>(ws: &mut S, msg: &NodeInbound) -> Result<(), String>
where
    S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let raw = serde_json::to_string(msg).map_err(|e| e.to_string())?;
    ws.send(Message::Text(raw.into()))
        .await
        .map_err(|e| e.to_string())
}
