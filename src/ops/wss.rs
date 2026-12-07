//! WSS server for node agents (`/api/ops/ws`) and live `NodeRegistry`.
//!
//! Protocol messages are JSON text frames:
//! - Inbound (`NodeInbound`): `enroll`, `hello`, `proof`, `heartbeat`, `result`
//! - Outbound (`HubOutbound`): `enrolled`, `challenge`, `authenticated`, `heartbeat_ack`, `action`, `revoke`, `error`

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use axum::{
    extract::{
        ws::{Message, WebSocket},
        State, WebSocketUpgrade,
    },
    response::IntoResponse,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use futures::{SinkExt, StreamExt};
use rand::RngCore;
use serde_json::Value;
use sqlx::{Row, SqlitePool};
use tokio::sync::{mpsc, oneshot, watch, Mutex, RwLock};

use crate::{
    db::now_ms,
    error::{AppError, AppResult},
    ops::nodes,
    state::AppState,
};

const CHALLENGE_TTL_MS: i64 = 30_000;
const OUTBOUND_CHANNEL_CAP: usize = 64;

pub use astermon_proto::protocol::{
    auth_challenge_message, ActionResultPayload, HubOutbound, NodeInbound,
};

#[derive(Clone)]
struct NodeSession {
    session_id: String,
    tx: mpsc::Sender<HubOutbound>,
    close_tx: watch::Sender<bool>,
    last_seen_at: i64,
}

type PendingActionMap = Arc<Mutex<HashMap<(String, String), oneshot::Sender<ActionResultPayload>>>>;

#[derive(Clone, Default)]
pub struct NodeRegistry {
    sessions: Arc<RwLock<HashMap<String, NodeSession>>>,
    pending_actions: PendingActionMap,
}

impl std::fmt::Debug for NodeRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeRegistry").finish()
    }
}

impl NodeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn is_online(&self, node_id: &str) -> bool {
        self.sessions.read().await.contains_key(node_id)
    }

    pub async fn online_node_ids(&self) -> HashSet<String> {
        self.sessions.read().await.keys().cloned().collect()
    }

    pub async fn register(
        &self,
        node_id: &str,
        session_id: String,
        tx: mpsc::Sender<HubOutbound>,
        close_tx: watch::Sender<bool>,
    ) {
        let prev = {
            let mut guard = self.sessions.write().await;
            guard.insert(
                node_id.to_string(),
                NodeSession {
                    session_id,
                    tx,
                    close_tx,
                    last_seen_at: now_ms(),
                },
            )
        };
        if let Some(old) = prev {
            let _ = old.tx.try_send(HubOutbound::Error {
                code: "superseded".into(),
                message: "newer session authenticated for this node".into(),
            });
            let _ = old.close_tx.send(true);
        }
    }

    async fn unregister_if_match(&self, node_id: &str, session_id: &str) {
        let mut guard = self.sessions.write().await;
        if let Some(existing) = guard.get(node_id) {
            if existing.session_id == session_id {
                guard.remove(node_id);
            }
        }
    }

    async fn touch_heartbeat(&self, node_id: &str, session_id: &str) {
        let mut guard = self.sessions.write().await;
        if let Some(existing) = guard.get_mut(node_id) {
            if existing.session_id == session_id {
                existing.last_seen_at = now_ms();
            }
        }
    }

    /// Dispatch a signed `ActionEnvelope` to a connected node and await its `result`.
    pub async fn send_action(
        &self,
        node_id: &str,
        action_id: &str,
        envelope: Value,
        timeout: Duration,
    ) -> AppResult<ActionResultPayload> {
        let tx = {
            let guard = self.sessions.read().await;
            guard
                .get(node_id)
                .map(|s| s.tx.clone())
                .ok_or_else(|| AppError::Conflict("node is offline".into()))?
        };

        let key = (node_id.to_string(), action_id.to_string());
        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut pending = self.pending_actions.lock().await;
            if pending.contains_key(&key) {
                return Err(AppError::Conflict("duplicate action_id in flight".into()));
            }
            pending.insert(key.clone(), resp_tx);
        }

        if tx.send(HubOutbound::Action { envelope }).await.is_err() {
            self.pending_actions.lock().await.remove(&key);
            return Err(AppError::Conflict("node connection closed".into()));
        }

        match tokio::time::timeout(timeout, resp_rx).await {
            Ok(Ok(payload)) => Ok(payload),
            Ok(Err(_)) => {
                self.pending_actions.lock().await.remove(&key);
                Err(AppError::Conflict(
                    "node disconnected before completing action".into(),
                ))
            }
            Err(_) => {
                self.pending_actions.lock().await.remove(&key);
                Err(AppError::bad_request("node action timed out"))
            }
        }
    }

    /// Deliver an inbound `result` frame. Returns `true` if a matching in-flight action existed.
    pub async fn complete_action(&self, node_id: &str, payload: ActionResultPayload) -> bool {
        let key = (node_id.to_string(), payload.action_id.clone());
        let waiter = self.pending_actions.lock().await.remove(&key);
        if let Some(tx) = waiter {
            let _ = tx.send(payload);
            true
        } else {
            false
        }
    }

    /// Immediately send `revoke`, close the live WebSocket session, and cancel in-flight actions.
    pub async fn disconnect_and_revoke(&self, node_id: &str, reason: &str) {
        let removed = self.sessions.write().await.remove(node_id);
        if let Some(sess) = removed {
            let _ = sess.tx.try_send(HubOutbound::Revoke {
                reason: reason.to_string(),
            });
            let _ = sess.close_tx.send(true);
        }
        let mut pending = self.pending_actions.lock().await;
        pending.retain(|(nid, _), _| nid != node_id);
    }
}

struct PendingChallenge {
    node_id: String,
    nonce: String,
    expires_at: i64,
    agent_version: String,
    supported_tools: Vec<String>,
}

pub async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: AppState) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<HubOutbound>(OUTBOUND_CHANNEL_CAP);
    let (close_tx, mut close_rx) = watch::channel(false);

    let writer = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = close_rx.changed() => {
                    if *close_rx.borrow() {
                        while let Ok(msg) = out_rx.try_recv() {
                            if let Ok(json) = serde_json::to_string(&msg) {
                                let _ = ws_tx.send(Message::Text(json.into())).await;
                            }
                        }
                        let _ = ws_tx.send(Message::Close(None)).await;
                        break;
                    }
                }
                maybe_msg = out_rx.recv() => {
                    match maybe_msg {
                        Some(msg) => {
                            if let Ok(json) = serde_json::to_string(&msg) {
                                if ws_tx.send(Message::Text(json.into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    });

    let session_id = uuid::Uuid::new_v4().to_string();
    let mut challenge: Option<PendingChallenge> = None;
    let mut authed_node_id: Option<String> = None;

    while let Some(Ok(frame)) = ws_rx.next().await {
        let text = match frame {
            Message::Text(t) => t,
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Binary(_) => {
                let _ = out_tx
                    .send(HubOutbound::Error {
                        code: "invalid_frame".into(),
                        message: "binary frames are not supported".into(),
                    })
                    .await;
                break;
            }
        };

        let inbound: NodeInbound = match serde_json::from_str(&text) {
            Ok(m) => m,
            Err(e) => {
                let _ = out_tx
                    .send(HubOutbound::Error {
                        code: "invalid_json".into(),
                        message: format!("malformed message: {e}"),
                    })
                    .await;
                continue;
            }
        };

        match inbound {
            NodeInbound::Enroll { token, pubkey_b64 } => {
                match nodes::redeem_enrollment_token(&state.db, &token, &pubkey_b64).await {
                    Ok(enrolled) => {
                        let _ = out_tx
                            .send(HubOutbound::Enrolled {
                                node_id: enrolled.node_id,
                                label: enrolled.label,
                                hub_pubkey_b64: state.hub_keys.pubkey_b64(),
                            })
                            .await;
                    }
                    Err(e) => {
                        let _ = out_tx
                            .send(HubOutbound::Error {
                                code: "enroll_failed".into(),
                                message: e.to_string(),
                            })
                            .await;
                        break;
                    }
                }
            }
            NodeInbound::Hello {
                node_id,
                agent_version,
                supported_tools,
            } => match fetch_active_node_pubkey(&state.db, &node_id).await {
                Ok(Some(_)) => {
                    let mut nonce_bytes = [0u8; 32];
                    rand::rng().fill_bytes(&mut nonce_bytes);
                    let nonce = B64.encode(nonce_bytes);
                    challenge = Some(PendingChallenge {
                        node_id,
                        nonce: nonce.clone(),
                        expires_at: now_ms() + CHALLENGE_TTL_MS,
                        agent_version,
                        supported_tools,
                    });
                    let _ = out_tx
                        .send(HubOutbound::Challenge {
                            nonce,
                            hub_pubkey_b64: state.hub_keys.pubkey_b64(),
                        })
                        .await;
                }
                Ok(None) => {
                    let _ = out_tx
                        .send(HubOutbound::Revoke {
                            reason: "unknown or revoked node".into(),
                        })
                        .await;
                    break;
                }
                Err(e) => {
                    let _ = out_tx
                        .send(HubOutbound::Error {
                            code: "internal".into(),
                            message: e.to_string(),
                        })
                        .await;
                    break;
                }
            },
            NodeInbound::Proof {
                node_id,
                nonce,
                signature_b64,
            } => {
                // Single-use: take() consumes the pending challenge immediately.
                let Some(pending) = challenge.take() else {
                    let _ = out_tx
                        .send(HubOutbound::Error {
                            code: "no_challenge".into(),
                            message: "no active challenge (replay or missing hello)".into(),
                        })
                        .await;
                    break;
                };
                if pending.node_id != node_id
                    || pending.nonce != nonce
                    || now_ms() >= pending.expires_at
                {
                    let _ = out_tx
                        .send(HubOutbound::Error {
                            code: "challenge_invalid".into(),
                            message: "challenge mismatch or expired".into(),
                        })
                        .await;
                    break;
                }

                let pubkey = match fetch_active_node_pubkey(&state.db, &node_id).await {
                    Ok(Some(pk)) => pk,
                    Ok(None) => {
                        let _ = out_tx
                            .send(HubOutbound::Revoke {
                                reason: "node revoked or unknown".into(),
                            })
                            .await;
                        break;
                    }
                    Err(e) => {
                        let _ = out_tx
                            .send(HubOutbound::Error {
                                code: "internal".into(),
                                message: e.to_string(),
                            })
                            .await;
                        break;
                    }
                };

                if verify_proof(&pubkey, &node_id, &nonce, &signature_b64).is_err() {
                    let _ = out_tx
                        .send(HubOutbound::Error {
                            code: "invalid_signature".into(),
                            message: "challenge signature verification failed".into(),
                        })
                        .await;
                    break;
                }

                if let Err(e) = mark_node_online(
                    &state.db,
                    &node_id,
                    &pending.agent_version,
                    &pending.supported_tools,
                )
                .await
                {
                    let _ = out_tx
                        .send(HubOutbound::Error {
                            code: "internal".into(),
                            message: e.to_string(),
                        })
                        .await;
                    break;
                }

                state
                    .node_registry
                    .register(
                        &node_id,
                        session_id.clone(),
                        out_tx.clone(),
                        close_tx.clone(),
                    )
                    .await;
                authed_node_id = Some(node_id.clone());

                let _ = out_tx
                    .send(HubOutbound::Authenticated {
                        node_id: node_id.clone(),
                        hub_pubkey_b64: state.hub_keys.pubkey_b64(),
                    })
                    .await;
                state.events.publish(
                    "ops.fleet",
                    serde_json::json!({ "nodeId": node_id, "online": true }),
                );
            }
            NodeInbound::Heartbeat { metrics, .. } => {
                let Some(ref nid) = authed_node_id else {
                    let _ = out_tx
                        .send(HubOutbound::Error {
                            code: "unauthenticated".into(),
                            message: "authenticate before heartbeat".into(),
                        })
                        .await;
                    break;
                };
                state.node_registry.touch_heartbeat(nid, &session_id).await;
                let now = now_ms();
                let _ = sqlx::query(
                    "UPDATE nodes SET last_seen_at = ? WHERE id = ? AND status != 'revoked'",
                )
                .bind(now)
                .bind(nid)
                .execute(&state.db)
                .await;
                if let Some(m) = metrics {
                    crate::ops::fleet_status::ingest_heartbeat_and_rollup(&state, nid, &m).await;
                }
                let _ = out_tx.send(HubOutbound::HeartbeatAck { ts: now }).await;
            }
            NodeInbound::Result {
                action_id,
                ok,
                exit_code,
                stdout,
                stderr,
                data,
                error,
                duration_ms,
            } => {
                let Some(ref nid) = authed_node_id else {
                    let _ = out_tx
                        .send(HubOutbound::Error {
                            code: "unauthenticated".into(),
                            message: "authenticate before sending results".into(),
                        })
                        .await;
                    break;
                };
                let accepted = state
                    .node_registry
                    .complete_action(
                        nid,
                        ActionResultPayload {
                            action_id: action_id.clone(),
                            ok,
                            exit_code,
                            stdout,
                            stderr,
                            data,
                            error,
                            duration_ms,
                        },
                    )
                    .await;
                if !accepted {
                    tracing::warn!(node_id = %nid, action_id = %action_id, "dropped unsolicited or replayed action result");
                }
            }
            NodeInbound::RequestUpdateTarball {
                action_id,
                version,
                arch,
            } => {
                let Some(ref _nid) = authed_node_id else {
                    let _ = out_tx
                        .send(HubOutbound::Error {
                            code: "unauthenticated".into(),
                            message: "authenticate before requesting update tarball".into(),
                        })
                        .await;
                    break;
                };
                match crate::ops::node_updates::NodeUpdateCache::load_verified_tarball(
                    &state.config,
                    &version,
                    &arch,
                ) {
                    Ok((sha256, bytes)) => {
                        const CHUNK_BYTES: usize = 256 * 1024;
                        let total_chunks = bytes.len().div_ceil(CHUNK_BYTES).max(1) as u32;
                        for (idx, chunk) in bytes.chunks(CHUNK_BYTES).enumerate() {
                            let _ = out_tx
                                .send(HubOutbound::UpdateTarballChunk {
                                    action_id: action_id.clone(),
                                    index: idx as u32,
                                    total_chunks,
                                    sha256: sha256.clone(),
                                    data_b64: B64.encode(chunk),
                                })
                                .await;
                        }
                    }
                    Err(message) => {
                        let _ = out_tx
                            .send(HubOutbound::UpdateTarballError { action_id, message })
                            .await;
                    }
                }
            }
        }
    }

    if let Some(nid) = authed_node_id {
        state
            .node_registry
            .unregister_if_match(&nid, &session_id)
            .await;
    }

    let _ = close_tx.send(true);
    let _ = writer.await;
}

async fn fetch_active_node_pubkey(
    pool: &SqlitePool,
    node_id: &str,
) -> AppResult<Option<VerifyingKey>> {
    let row = sqlx::query(
        "SELECT nk.pubkey_b64
         FROM nodes n
         JOIN node_keys nk ON nk.node_id = n.id
         WHERE n.id = ? AND n.status != 'revoked' AND nk.active = 1
         ORDER BY nk.created_at DESC
         LIMIT 1",
    )
    .bind(node_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };
    let b64: String = row.get("pubkey_b64");
    let raw = B64
        .decode(b64.trim().as_bytes())
        .map_err(|_| AppError::internal("corrupt node public key in db"))?;
    let arr: [u8; 32] = raw
        .try_into()
        .map_err(|_| AppError::internal("corrupt node public key length"))?;
    let vk = VerifyingKey::from_bytes(&arr)
        .map_err(|_| AppError::internal("invalid Ed25519 node public key in db"))?;
    Ok(Some(vk))
}

fn verify_proof(
    pubkey: &VerifyingKey,
    node_id: &str,
    nonce: &str,
    signature_b64: &str,
) -> Result<(), ()> {
    let sig_bytes = B64
        .decode(signature_b64.trim().as_bytes())
        .map_err(|_| ())?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| ())?;
    let msg = auth_challenge_message(node_id, nonce);
    pubkey.verify(msg.as_bytes(), &sig).map_err(|_| ())
}

async fn mark_node_online(
    pool: &SqlitePool,
    node_id: &str,
    agent_version: &str,
    supported_tools: &[String],
) -> AppResult<()> {
    let now = now_ms();
    let tools_json = serde_json::to_string(supported_tools).unwrap_or_else(|_| "[]".into());
    sqlx::query(
        "UPDATE nodes
         SET agent_version = ?, supported_tools = ?, last_seen_at = ?
         WHERE id = ? AND status != 'revoked'",
    )
    .bind(agent_version)
    .bind(tools_json)
    .bind(now)
    .bind(node_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn challenge_proof_verification_rejects_wrong_node_or_nonce() {
        let sk = SigningKey::from_bytes(&[0x33u8; 32]);
        let vk = sk.verifying_key();
        let msg = auth_challenge_message("node_a", "nonce_1");
        let sig = B64.encode(sk.sign(msg.as_bytes()).to_bytes());

        assert!(verify_proof(&vk, "node_a", "nonce_1", &sig).is_ok());
        assert!(verify_proof(&vk, "node_b", "nonce_1", &sig).is_err());
        assert!(verify_proof(&vk, "node_a", "nonce_2", &sig).is_err());
    }

    #[tokio::test]
    async fn registry_dispatches_completes_rejects_replay_and_revokes() {
        let reg = NodeRegistry::new();
        let (tx, mut rx) = mpsc::channel(8);
        let (close_tx, close_rx) = watch::channel(false);

        reg.register("node_1", "s1".into(), tx, close_tx).await;
        assert!(reg.is_online("node_1").await);

        let reg_clone = reg.clone();
        let waiter = tokio::spawn(async move {
            reg_clone
                .send_action(
                    "node_1",
                    "act_1",
                    serde_json::json!({"action_id": "act_1"}),
                    Duration::from_secs(2),
                )
                .await
        });

        let sent = rx.recv().await.unwrap();
        assert!(matches!(sent, HubOutbound::Action { .. }));

        let ok = reg
            .complete_action(
                "node_1",
                ActionResultPayload {
                    action_id: "act_1".into(),
                    ok: true,
                    exit_code: Some(0),
                    stdout: Some("healthy".into()),
                    stderr: None,
                    data: None,
                    error: None,
                    duration_ms: Some(5),
                },
            )
            .await;
        assert!(ok);

        // Replay of the same action_id must be rejected.
        let replay = reg
            .complete_action(
                "node_1",
                ActionResultPayload {
                    action_id: "act_1".into(),
                    ok: true,
                    exit_code: Some(0),
                    stdout: None,
                    stderr: None,
                    data: None,
                    error: None,
                    duration_ms: None,
                },
            )
            .await;
        assert!(!replay);

        let res = waiter.await.unwrap().unwrap();
        assert!(res.ok);
        assert_eq!(res.stdout.as_deref(), Some("healthy"));

        reg.disconnect_and_revoke("node_1", "revoked").await;
        assert!(!reg.is_online("node_1").await);
        assert!(*close_rx.borrow());
        let rev_frame = rx.recv().await.unwrap();
        assert!(matches!(rev_frame, HubOutbound::Revoke { .. }));
    }
}
