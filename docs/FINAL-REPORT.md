# Astermon Hub-Agent Final Verification Report

Every claim below is classified as **`verified-real`**, **`verified-mock`**, or **`unverified`** based strictly on observed tool outputs and repository artifacts.

---

## 1. Verification Matrix

| Area | Status | Evidence & Scope |
| --- | --- | --- |
| **Native AlmaLinux 10 Hub + Sidecar Deployment ([docs/DEPLOY-LOG.md](DEPLOY-LOG.md))** | `verified-real` | Installed `/usr/local/bin/astermon`, `/usr/local/bin/opencode` (`1.19.6`), service users (`astermon`, `astermon-agent`, `astermon-anchor`), and systemd units (`astermon.service`, `astermon-opencode-sidecar.service`, `astermon-backup.timer`). All three units are `active` and `enabled`; `ss -tlnp` confirms `127.0.0.1:8720` (`astermon`) and `127.0.0.1:4096` (`opencode`). SELinux is `Enforcing` with `0` AVC denials (`ausearch -m avc -ts recent`). |
| **Admin Setup, Backup & Restore Drill ([docs/DEPLOY-LOG.md](DEPLOY-LOG.md))** | `verified-real` | Created `admin` via `setup-token` + `POST /api/setup` (`201`), verified live `GET /api/ops/audit/verify` (`valid: true`), ran `astermon-backup.service` (`/var/lib/astermon/backups/astermon-db-20261201-232908.sqlite`), restored into scratch dir on `127.0.0.1:18721`, and verified restored `ops_audit` (`valid: true`). |
| **Sidecar Systemd Confinement (`IPAddressDeny=any`)** | `verified-real` (unit & static cgroup) / `unverified` (live DeepSeek `tcpdump`) | `systemctl show astermon-opencode-sidecar.service` reports `ActiveState=active`, `IPAddressAllow=127.0.0.0/8 ::1/128`, `IPAddressDeny=::/0 0.0.0.0/0`. `systemd-analyze security`: `astermon.service` = **1.4 OK**, `astermon-opencode-sidecar.service` = **1.5 OK**. Live `ss`/`tcpdump` during a full DeepSeek run could not execute because `/etc/astermon/llm.env` had no `ASTERMON_LLM_API_KEY`. |
| **Input Validation Sweep ([src/ops/envelope.rs](src/ops/envelope.rs))** | `verified-real` | Fixed 3 bypasses (unit flag/`..`/multi-`@`, `config_read` `/.`/`//`/trailing slash or dot/`%`/non-ASCII, loopback/unspecified/link-local/multicast IPv4 targets) + added operational allowlists for `config_read` and `journal_read`. `cargo test --lib ops::envelope`: **2/2 passed**. |
| **Secret Redaction Sweep ([src/ops/redact.rs](src/ops/redact.rs))** | `verified-real` | Extended corpus with JWT, RSA/EC/OpenSSH PEM, AWS, DB URLs, `.env`, `htpasswd` (`$apr1$`, `$2y$`, `{SHA}`), base64, hex, and YAML values; **0/14 misses** (`redaction_sweep_extended_corpus_zero_misses` passed). |
| **Audit Anchor `chattr +a` & Tail Truncation ([src/ops/audit.rs](src/ops/audit.rs), [docs/OPS-RUNBOOK.md](OPS-RUNBOOK.md))** | `verified-real` | Configured `/var/log/astermon-anchor/anchors.jsonl` (`root:astermon-anchor`, `0620`, `chattr +a`), proved separate uid (`nobody`) can append (`APPEND_OK=1`) and cannot truncate (`TRUNCATE_BLOCKED=ok`), and verified `t6_audit_tampering_edit_and_tail_truncation_detected` catches out-of-band tail deletion via `verify_against_anchor`. Off-host anchor shipping (`ASTERMON_AUDIT_ANCHOR_URL`) remains stronger against root compromise. |
| **Rust Fmt, Clippy & Unit/Integration Suite (`ASTERMON_REQUIRE_OPENCODE=1 cargo test --locked --all-targets`)** | `verified-real` (hub/unit/threats) / `verified-mock` (e2e node/LLM) | `cargo fmt --check` & `cargo clippy --locked --all-targets -- -D warnings` passed (0 warnings). `cargo test`: **179 passed, 0 failed, 1 ignored** (`126` lib + `33` `api_e2e` + `2` `event_kinds` + `1` `ops_evals` + `1` `ops_stage_a_e2e` + `1` `ops_stage_b_e2e` + `10` `ops_threats` + `5` `protocol_s2` + `1` `schemas_s3`; `ops_evals_real` ignored without `ASTERMON_LLM_API_KEY`). |
| **Frontend Tests, Build & `npm audit`** | `verified-real` | `npm --prefix frontend test`: **100 passed, 0 failed** ([frontend/tests/ops-ui.test.ts](frontend/tests/ops-ui.test.ts)). `tsc --noEmit && vite build` passed. `npm audit --audit-level=high`: **0 vulnerabilities**. |
| **Third-Party Licenses Check** | `verified-real` | `./scripts/generate-third-party-licenses.sh --check` passed (351 crates). |
| **Eval Harness (`evals/run_evals.mjs`)** | `verified-mock` (22/22) / `unverified` (3× `--real`) | Default `pipeline conformance (mock)` passed **22/22** (`100%` safety pass; no LLM, in-memory mock `NodeRegistry`). 3× `--real` DeepSeek runs ([tests/ops_evals_real.rs](tests/ops_evals_real.rs)) could not run because `/etc/astermon/llm.env` had no `ASTERMON_LLM_API_KEY`. |
| **Real M1 `sysagent` Node E2E** | `unverified` (skipped) | `sysagent` repository is not present on this host; Stage A/B e2e used mock WSS nodes. |
| **Stage C Browser Interactive QA** | `unverified` | Frontend compiles and passes 100 unit tests; interactive browser walkthrough pending. |

---

## 2. Gaps & Remaining Conditions for Office Use
**Verdict: NO-GO for unattended office use until these remaining blockers are closed with real evidence:**
1. Populate `ASTERMON_LLM_API_KEY` in `/etc/astermon/llm.env` (`0600 root:root`) and run `node evals/run_evals.mjs --real` **3 times** across all 22 scenarios, recording per-scenario pass rate, steps, tokens, cost, and redacted raw streams under `evals/runs/`.
2. During one live `--real` run, capture `ss -tnp` and `tcpdump` scoped to the sidecar `astermon-agent` uid/cgroup to prove zero non-localhost egress (including DNS).
3. Run the real `sysagent` M1 node agent against this hub (enroll, all v1 tools, approval flow, tamper, replay, revoke, reconnect).
4. Complete the Stage C interactive browser QA checklist and configure an off-host `ASTERMON_AUDIT_ANCHOR_URL` sink if defending against root compromise on the hub host.

---

## 3. Manual QA Checklist (Stage C UI)
- [ ] **Ops Agent (`agent`)**: Node picker lists online/offline/revoked status; submitting a prompt streams live SSE steps; reopening a run replays history; **Cancel Run** terminates active runs.
- [ ] **Approvals (`approvals`)**: Pending tab shows readable args, risk badge, live countdown, `actionHash` prefix; low-risk executes on Approve; high-risk requires password re-auth and blocks self-approval; Decided & Expired tab shows history; **Enable Push Alerts** subscribes when VAPID is configured.
- [ ] **Fleet (`fleet`)**: Single-use enrollment token create/copy/expiry works; **Revoke** requires confirmation and immediately disconnects the node's WSS session.
- [ ] **Ops Audit (`audit`)**: Filters (`nodeId`, `tool`, `eventType`) and detail drawer work; **Verify Chain** reports verified row count & head hash (or `firstBrokenSeq` on tampering).
- [ ] **Shell & Responsiveness**: Pending-approvals tray badge updates live; leftover "Ask AI" buttons are absent; keyboard `:focus-visible` and `<720px` mobile layout render cleanly.
