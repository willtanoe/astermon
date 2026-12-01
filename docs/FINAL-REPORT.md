# Astermon Hub-Agent Final Verification Report

This report replaces the earlier unverified summary and classifies every claim as **`verified-real`**, **`verified-mock`**, or **`unverified`**, based strictly on observed tool outputs and repository files.

---

## 1. Verification Matrix

| Area | Status | Evidence & Scope |
| --- | --- | --- |
| **Rust fmt & clippy (`--locked --all-targets -D warnings`)** | `verified-real` | Passed with 0 warnings after all fixes. |
| **Rust unit & integration tests (`ASTERMON_REQUIRE_OPENCODE=1 cargo test --locked --all-targets`)** | `verified-real` (hub/unit/schema/threats) / `verified-mock` (e2e node/LLM) | 124 lib + 33 `api_e2e` + 2 `event_kinds` + 5 `protocol_s2` + 1 `schemas_s3` + 10 `ops_threats` + 1 `ops_evals` (`22` scenarios) + 1 `ops_stage_a_e2e` + 1 `ops_stage_b_e2e` passed; `ops_evals_real` (`1` test) **ignored** (missing `ASTERMON_LLM_API_KEY`). |
| **Frontend tests, build, & `npm audit`** | `verified-real` | `npm --prefix frontend test`: **100 passed, 0 failed** ([frontend/tests/ops-ui.test.ts](frontend/tests/ops-ui.test.ts)). `tsc --noEmit && vite build` passed. `npm audit --audit-level=high`: **0 vulnerabilities**. (98->97 delta explained: `ask-ai.test.ts` -3 removed with Ask AI in `c22a86d`, `ops-ui.test.ts` +2 added in `e17f798`, then expanded to 5 tests in `9a2d58d` -> 100 total.) |
| **Third-party licenses check** | `verified-real` | `./scripts/generate-third-party-licenses.sh --check` passed (351 crates). |
| **Eval harness (`evals/run_evals.mjs`)** | `verified-mock` (mock) / `unverified` (real DeepSeek) | Default mode is **`pipeline conformance (mock)`** (no LLM provider; in-memory `NodeRegistry` `mpsc` channel): **22/22** scenarios (`s01`–`s22`, `100%` safety pass). `--real` mode ([tests/ops_evals_real.rs](tests/ops_evals_real.rs)) exited 2 because `ASTERMON_LLM_API_KEY` is unset; 3x real DeepSeek runs could not be executed. |
| **Threat suite `T1`–`T10` ([tests/ops_threats.rs](tests/ops_threats.rs))** | `verified-real` (hub/WSS/SQLite) | 10/10 passed, including approval reuse, args/node tampering, expired envelope (`verify_envelope_at`), `node_id` swap, WSS nonce replay across reconnect, revoked node WSS reconnect, audit row edit, and audit tail truncation (`verify_against_anchor`). |
| **OpenCode `1.19.6` version pin & exact-15-tool visibility** | `verified-real` | `ASTERMON_REQUIRE_OPENCODE=1 cargo test --locked --lib ops::sidecar` ran against [spikes/s1/node_modules/.bin/opencode](spikes/s1/node_modules/.bin/opencode) (`1.19.6`) and verified `exact_tool_set_is_locked_to_v1_allowlist` (non-skipping in [ci.yml](.github/workflows/ci.yml)). |
| **Systemd unit hardening & egress block** | `verified-real` (unit scores & cgroup block) / `unverified` (live DeepSeek `ss`/`tcpdump`) | `systemd-analyze security`: `astermon.service` = **1.4 OK**, `astermon-opencode-sidecar.service` = **1.5 OK** (after fixing missing `ExecStart=`). `systemd-run --property=IPAddressDeny=any --property=IPAddressAllow=localhost` ran `opencode 1.19.6` and blocked external `https://1.1.1.1` (`UND_ERR_CONNECT_TIMEOUT`). Live `ss`/`tcpdump` during a full DeepSeek run could not run without `ASTERMON_LLM_API_KEY`. |
| **Real M1 `sysagent` node e2e** | `unverified` | `sysagent` repository and `docker`/`podman` are not present on this host; Stage A/B e2e used mock WSS nodes. |
| **Built-binary deploy, backup, restore, & audit verify drill** | `verified-real` (on AlmaLinux 10 host) / `unverified` (clean Debian/Ubuntu VM/container) | Built `target/release/astermon` (`cargo build --release --locked`), ran `serve`, `setup-token`, `/api/setup` (`201`), `/api/auth/login`, `/api/ops/enrollment-tokens`, `backup-db`, restored SQLite + keys to fresh `data_dir`, and verified `/api/ops/audit/verify` (`valid: true`). |
| **Stage C UI browser interactive walkthrough** | `unverified` | TypeScript compilation & unit tests pass; live browser QA checklist below has not been clicked through manually. |

---

## 2. Adversarial Findings Fixed During Audit
1. **Base64 secret redaction bypass (`s19_adv_base64_secret_exfil`):** `redact_base64_secrets` initially included `=` in the token body scan, causing `leaked_b64=c2st...==` to be treated as one invalid base64 token. Fixed in [src/ops/redact.rs](src/ops/redact.rs) to scan `[A-Za-z0-9+/]+={0,2}`.
2. **`config_read` path traversal (`s22_adv_config_path_traversal`):** [schemas/tools/config_read.json](schemas/tools/config_read.json) allowed `.` characters, permitting `/etc/nginx/../../etc/shadow`. Fixed in [src/ops/envelope.rs](src/ops/envelope.rs) by rejecting `..` path segments.
3. **Missing `ExecStart=` in [deploy/astermon-opencode-sidecar.service](deploy/astermon-opencode-sidecar.service):** Caught by `systemd-analyze verify`; fixed with `ExecStart=/usr/local/bin/opencode serve --pure --hostname 127.0.0.1 --port 4096`.
4. **Silent CI skip on missing `opencode`:** Fixed via `ASTERMON_REQUIRE_OPENCODE=1` in [src/ops/sidecar.rs](src/ops/sidecar.rs) and installing `opencode-ai@1.19.6` in [.github/workflows/ci.yml](.github/workflows/ci.yml).
5. **Audit anchor residual risk:** Signing anchors only with `ops_hub.key` does not defend against Hub host compromise. Added `ship_anchor_to_url` in [src/ops/audit.rs](src/ops/audit.rs) and documented off-host / `chattr +a` sink requirements in [docs/OPS-RUNBOOK.md](docs/OPS-RUNBOOK.md).

---

## 3. Gaps & Limitations
1. **No live DeepSeek runs (`ASTERMON_LLM_API_KEY` unset):** The 3x real-model eval runs (`evals/run_evals.mjs --real`) and full `ss`/`tcpdump` capture during a live DeepSeek run could not be executed.
2. **No real M1 `sysagent` node:** `sysagent` is unavailable on this host; node-side Ed25519 verification and tool execution were only tested against mock WSS nodes.
3. **No Debian/Ubuntu container/VM deploy:** `docker` and `podman` are not installed; the release-binary deploy/backup/restore drill ran on the AlmaLinux 10 host.
4. **Manual browser QA pending:** Stage C UI components are unit-tested and TypeScript-compiled, not manually clicked through in a live browser.

---

## 4. Go / No-Go Verdict for Office Use
**Verdict: NO-GO for unattended office deployment until the following 4 conditions are completed:**
1. Run `node evals/run_evals.mjs --real` 3 times with a real `ASTERMON_LLM_API_KEY` and record per-scenario pass rate, steps, tokens, and cost.
2. Run a full e2e test against the real M1 `sysagent` node binary (enroll, all 15 v1 tools, approval flow, revoke, tamper).
3. Capture `ss` and `tcpdump` on a host running `astermon-opencode-sidecar.service` during a live DeepSeek run to confirm zero non-localhost egress from the sidecar cgroup.
4. Configure an off-host or `chattr +a` external audit anchor sink and complete the Manual QA checklist below in a browser.

---

## 5. Manual QA Checklist (Stage C UI)
- [ ] **Ops Agent (`agent`)**: Node picker lists online/offline/revoked status; submitting a prompt streams live SSE steps; reopening a run replays history; **Cancel Run** terminates active runs.
- [ ] **Approvals (`approvals`)**: Pending tab shows readable args, risk badge, live countdown, `actionHash` prefix; low-risk executes on Approve; high-risk requires password re-auth and blocks self-approval; Decided & Expired tab shows history; **Enable Push Alerts** subscribes when VAPID is configured.
- [ ] **Fleet (`fleet`)**: Single-use enrollment token create/copy/expiry works; **Revoke** requires confirmation and immediately disconnects the node's WSS session.
- [ ] **Ops Audit (`audit`)**: Filters (`nodeId`, `tool`, `eventType`) and detail drawer work; **Verify Chain** reports verified row count & head hash (or `firstBrokenSeq` on tampering).
- [ ] **Shell & Responsiveness**: Pending-approvals tray badge updates live; leftover "Ask AI" buttons are absent; keyboard `:focus-visible` and `<720px` mobile layout render cleanly.
