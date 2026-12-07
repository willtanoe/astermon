# How Nodes Connect to the Hub

This document explains the enrollment, authentication, signed execution, clock-sync, and reconnection model between `astermon-node` and the Astermon hub.

## Placeholders Used in This Guide

| Placeholder | What it is | Where to get it | Example |
| --- | --- | --- | --- |
| `<HUB_URL>` | Reachable hub base URL | Your hub reverse-proxy URL or `http://192.0.2.10:8270` | `https://hub.example.com` |
| `<ENROLL_TOKEN>` | Single-use enrollment token (`enr_...`, 15-min TTL) | **Fleet > Create Token** in the hub UI | `enr_...` |
| `<NODE_ID>` | Assigned node identifier (`node_...`) | Printed during `enroll` or shown in **Fleet** | `node_0123456789ab` |

## 1. Connection & Execution Flow

1. **Enrollment (once per node):** The operator creates a single-use `<ENROLL_TOKEN>` on the hub (which also displays the hub's SHA-256 public key fingerprint) and installs the node by downloading `astermon-node-<VERSION>-linux-<ARCH>.tar.gz` and `SHA256SUMS`, verifying the checksum, extracting `install-node.sh` from the tarball, and running `install-node.sh --hub-url <HUB_URL> --hub-fingerprint <SHA256> --tarball ... --sha256 ... --token-stdin` (using `bash` directly as `root` or `sudo` when non-root). `astermon-node enroll` generates a fresh Ed25519 keypair in `0600` `/var/lib/astermon-node/node.key`, connects over WebSocket to `<HUB_URL>/api/ops/ws`, sends its public key plus `<ENROLL_TOKEN>` in an `Enroll` frame, verifies the received `hub_pubkey_b64` against `--hub-fingerprint` if provided (refusing enrollment and writing nothing on mismatch), and stores `<NODE_ID>`, the pinned hub Ed25519 public key, and `<HUB_URL>` in `/var/lib/astermon-node/identity.json`. Without `--hub-fingerprint` over plain `http://` (`ws://`), the hub key is trusted on first use (TOFU) with a warning. The hub marks the enrollment token as used (`used_at`) so it can never be reused. All runtime envelopes, including `self_update`, continue verifying against the pinned `hub_pubkey_b64`.
2. **Challenge-Response & Persistent Outbound WSS/WS:** `astermon-node run` opens an outbound WebSocket to `/api/ops/ws` (`wss://` when `<HUB_URL>` is `https://`, `ws://` when `http://`). The hub sends a random `nonce` challenge; the node signs `(node_id, nonce, timestamp_ms)` with `node.key`; the hub verifies the signature against `node_keys` and brings the session online. When `<HUB_URL>` uses plain `http://`, both the initial `<ENROLL_TOKEN>` and subsequent Ed25519-signed envelopes travel over unencrypted `ws://` (authenticated by Ed25519, not encrypted); restrict `http://` / `ws://` to trusted LANs/VPNs and use `https://` (`wss://`) behind a TLS reverse proxy elsewhere.
3. **Signed Action Envelopes:** Every tool call is JCS-canonicalized, bound to an `action_hash`, assigned a unique nonce and short expiry window, and signed by the hub's Ed25519 key (`ops_hub.key`).

```mermaid
sequenceDiagram
    participant Op as Operator
    participant Hub as Astermon Hub
    participant Node as astermon-node

    Op->>Hub: Create single-use ENROLL_TOKEN
    Hub-->>Op: enr_... (15m TTL)
    Node->>Node: Generate Ed25519 keypair (0600 node.key)
    Node->>Hub: WSS /api/ops/ws Enroll (token + pubkey)
    Hub->>Hub: Hash & consume token, store node + pubkey
    Hub-->>Node: node_id + hub_pubkey (saved to identity.json)

    loop Outbound WSS Connection
        Node->>Hub: Connect WSS /api/ops/ws
        Hub-->>Node: AuthChallenge (nonce, server_time_ms)
        Node->>Hub: AuthResponse (signed with node.key)
        Hub-->>Node: AuthOk (node online in Fleet)
    end

    Hub->>Node: Signed ActionEnvelope (tool, JCS args, action_hash, exp, nonce)
    Node->>Node: Verify hub sig, node_id, exp, nonce, policy.toml, schema, hash
    Node-->>Hub: Redacted ActionResultPayload
```

In the web UI, mutating actions pause in **Ops Agent** with an inline approval card and appear in parity inside the **Approvals** queue until an authorized operator approves or rejects them:

![Astermon Ops Agent Chat](images/agent-chat.png)

![Astermon Approvals Queue](images/approvals.png)

## 2. What the Hub Signs vs What the Node Verifies

- **Hub signs (`ops_hub.key`):** `action_id`, `node_id`, `tool`, `tool_version`, JCS-canonicalized `args`, `action_hash` (SHA-256 of canonical action), `expires_at`, and single-use `nonce`.
- **Node verifies before `execve` (no shell):**
  1. Valid Ed25519 signature from the pinned `hub_pubkey` in `identity.json`.
  2. `node_id` matches the local node's ID.
  3. Current time is within the envelope's `expires_at` window (not expired, not far in the future).
  4. `nonce` has not been seen before (replay cache).
  5. `tool`, target `unit`, `allowed_config_paths`, `protected_ips`, and `is_protected_hub_unit` pass `/etc/astermon-node/policy.toml`.
  6. Arguments validate against the shared JSON Schema in `astermon-proto`.
  7. Computed `action_hash` matches the signed `action_hash`.

## 3. Why Clock Sync Matters

Both challenge-response (`AuthChallenge` / `AuthResponse`) and signed `ActionEnvelope` expiry checks enforce bounded timestamps (`exp` / `skew`). If the hub or node clock drifts by more than a few seconds, nodes can reject valid envelopes as expired or fail WebSocket authentication. Check NTP synchronization on both hub and nodes with `timedatectl`:

```bash
timedatectl status
```

Example output:

```text
               Local time: Thu 2026-12-03 12:00:00 UTC
           Universal time: Thu 2026-12-03 12:00:00 UTC
                 RTC time: Thu 2026-12-03 12:00:00
                Time zone: UTC (UTC, +0000)
System clock synchronized: yes
              NTP service: active
          RTC in local TZ: no
```

Ensure `System clock synchronized: yes` and `NTP service: active` (for example via `chronyd` or `systemd-timesyncd`).

## 4. Reconnect, Restart, Revoke, and Token Reuse

- **Reconnect / Hub restart:** `astermon-node` automatically reconnects with exponential backoff (`systemd` `Restart=on-failure`, `RestartSec=3`). On hub restart, `RunEngine::recover_stale` marks any in-flight `running` or `waiting_approval` runs as `failed` (`hub_restarted`) and never re-runs mutating tools automatically.
- **Revoke & Rename:** Administrators can rename nodes in **Fleet** (`PATCH /api/ops/nodes/{id}`) or revoke pending unused enrollment tokens (`DELETE /api/ops/enrollment-tokens/{id}`). Revoking an enrolled `<NODE_ID>` in **Fleet** (confirmed in-UI) terminates the WSS session with a revoke frame; `astermon-node` deletes `identity.json` and `node.key` and exits cleanly. A revoked node cannot reconnect with its old key.
- **Token reuse:** `<ENROLL_TOKEN>` is single-use, shown once in the UI until dismissed, and expires after 15 minutes; any second attempt fails with `unauthorized: invalid enrollment token`.
- **Enabling self-update on an already-enrolled node:** Use `install-node.sh --enable-self-update-only --tarball astermon-node-<VERSION>-linux-<ARCH>.tar.gz` after verifying `SHA256SUMS`. This preserves `identity.json` and avoids re-enrollment or issuing a new `<ENROLL_TOKEN>`.
- **Uniform absent-metric handling:** Older `astermon-node` agents that do not report newer overview fields (`arch`, swap, or policy metadata) report `null` and display `"not reported by this agent version"` in **Fleet** and **Resource Monitor**.

## 5. Nodes Behind NAT or a Reverse Proxy

Because `astermon-node` initiates the WebSocket connection **outbound** to `<HUB_URL>`, nodes work behind stateful firewalls, carrier-grade NAT, or VPCs without port forwarding. When placing a reverse proxy (nginx, Caddy, Cloudflare Tunnel) in front of the hub, ensure it passes `Upgrade` / `Connection: upgrade` headers and does not buffer WebSocket or SSE streams (see [docs/DEPLOY-HUB.md](DEPLOY-HUB.md#8-optional-tls-reverse-proxy-nginx)).
