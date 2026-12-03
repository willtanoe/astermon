# Cleanup and Disk Reduction Report

Date: 2026-12-02

## Pre-Cleanup Verification

- Confirmed no systemd unit `ExecStart` in `/etc/systemd/system/astermon*` points into `target/`.
- Confirmed `/usr/local/bin/astermon` (`12,380,408` bytes) and `/opt/astermon-node/astermon-node` (`5,270,528` bytes) are standalone installed copies, not symlinks into `target/`.
- Preserved `/usr/local/bin`, `/var/lib/astermon*`, `/etc/astermon*`, `/etc/astermon-node*`, `/etc/sudoers.d`, rustup/cargo toolchains, `~/services/hub`, and `evals/runs/`.

## Disk Usage Before vs After

| Path / Item | Before | After | Action |
|---|---:|---:|---|
| `target/debug` | `21G` | `3.3G` | Deleted `target/debug`, set `debug = "line-tables-only"` in `[profile.dev]` and `[profile.test]` in `Cargo.toml`, rebuilt full workspace test suite |
| `target/release` | `2.1G` | `2.1G` | Preserved untouched |
| `spikes/s1` | `412M` | `44K` | Deleted `spikes/s1/node_modules`; CI installs `opencode-ai@1.19.6` on demand |
| `~/.local` | `324M` | `324M` | Inspected (`bin` `273M`, `share/opencode` `51M`, `share/opentui` `1.4M`, `state` `28K`); no stale caches deleted |
| System & npm caches | - | - | Ran `npm cache clean --force` (39 files removed), `dnf clean all`, `journalctl --vacuum-size=200M` (0B archived freed) |

## Dependency & Dead-Code Audit

- **Rust (`Cargo.toml`):** Removed unused `tower-http` dependency. Regenerated `docs/THIRD-PARTY-LICENSES.md` (`351` crates -> `341` crates).
- **Frontend (`frontend/package.json`):** `npm --prefix frontend prune --dry-run` reported `up to date` (0 unused packages).
- **Gitignore:** Verified `git status --ignored -s` ignores `dist/`, `docs/DEPLOY-LOG.md`, `evals/runs/`, `frontend/dist/`, `frontend/node_modules/`, and `target/`.

## Git Object Store Summary (No History Rewrite)

`git count-objects -vH`:

- Loose objects: `1873` (`10.82 MiB`)
- Packed objects: `6359` in `1` pack (`36.78 MiB`)
- Largest blobs: historical PNG screenshots under `docs/screenshots/` and `tests/e2e/results/` (`514 KB`–`953 KB` each). History was preserved untouched.

## Post-Verification Leftover Cleanup (Item 7)

- **Hub Database (`/var/lib/astermon/astermon.db`):**
  - Kept real active node `node_cd77a9933b16` (`hub-colocated-node`), real active admin `willtanoe`, and all `47` `ops_audit` rows (append-only hash chain verified `valid: true` before and after via `GET /api/ops/audit/verify`).
  - Removed `2` revoked node records (`node_a3f5206597e4` `live-check-node`, `node_9531dc5c3273` revoked `hub-colocated-node`) with their `node_keys`/`node_scopes`, `4` failed/timed-out `ops_runs` referencing `node_9531dc5c3273` (`run_a856bf6b82834b16`, `run_ec77d5de5de447b3`, `run_0633c2822d2d4f06`, `run_4c43ee0e1cb24d57`), and `5` expired/used `enrollment_tokens`.
- **Filesystem:**
  - Removed `3` leftover `/tmp/astermon-*` directories (`/tmp/astermon-node-test-policy-801026`, `/tmp/astermon-node-test-policy-801177`, `/tmp/astermon-opencode-ver`) and `3` intermediate `evals/runs/` directories (`test_s01`, `verify1`, `verify1_seq`), keeping `dist/astermon-node-0.10.0-linux-x86_64.tar.gz` and the `run1`–`run3` / `r1`–`r3` eval artifacts.
- **Systemd:**
  - Removed `/etc/systemd/system/astermon-dummy-test.service`, ran `systemctl daemon-reload`, and confirmed `systemctl --failed` is empty (`0` failed units).
