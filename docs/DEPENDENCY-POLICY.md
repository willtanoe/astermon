# Dependency & GitHub Actions Policy

## 1. Dependabot Grouping & Schedule

[`.github/dependabot.yml`](../.github/dependabot.yml) configures automated dependency PRs with `open-pull-requests-limit: 3` per ecosystem:

| Ecosystem | Directory | Schedule | Grouping | Labels |
| --- | --- | --- | --- | --- |
| `github-actions` | `/` | Weekly | All actions in `github-actions` | `dependencies`, `github-actions` |
| `cargo` | `/` | Monthly | `minor` and `patch` in `cargo-minor-and-patch` | `dependencies`, `rust` |
| `npm` | `/frontend` | Monthly | `minor` and `patch` in `npm-minor-and-patch` | `dependencies`, `frontend` |

Cargo Dependabot PRs update `Cargo.lock` without regenerating [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md), so CI's `Third-party license inventory is up to date` check fails on them with the exact remediation command (`./scripts/generate-third-party-licenses.sh`). Cargo update groups are therefore applied by hand on `main` alongside `./scripts/generate-third-party-licenses.sh`, never via `pull_request_target` or Dependabot write access.

Weekly RustSec advisory scanning also runs independently of pushes via [`.github/workflows/advisories.yml`](../.github/workflows/advisories.yml) (`cron: '0 3 * * 1'`, `permissions: contents: read`, `cargo deny check advisories`) so new advisories on ignored crates are surfaced without requiring a commit.

## 2. Manual-Review Major Updates & Security Update Behavior

Semver-major updates for the following direct/sensitive dependencies are ignored in `dependabot.yml` (`update-types: ["version-update:semver-major"]`) and upgraded only by hand after review:

- **Crypto, auth & TLS (`hmac`, `sha2`, `ed25519-dalek`, `rand`, `argon2`, `aes-gcm`, `subtle`, `rustls`, `ureq`):** Envelope signing, action hashes, enrollment tokens, secret encryption, TLS, and password hashing depend on exact trait/API and wire-format stability.
- **Protocol & transport (`tokio-tungstenite`, `axum`):** Node WebSocket framing and HTTP/WS routing require manual integration verification.
- **Serialization of signed data & schema validation (`serde`, `serde_json`, `serde_json_canonicalizer`, `hex`, `base64`, `jsonschema`):** Signed `ActionEnvelope` JCS canonicalization, `action_hash`, and typed tool argument validation require strict stability.
- **Config parsing & database (`toml`, `sqlx`):** `toml` parses `astermon-hub.toml` and `policy.toml`; `sqlx` drives SQLite pooling, migrations, and queries.
- **Frontend compiler (`typescript`):** Major compiler releases (such as `typescript` 7) can break `tsc --noEmit` in `/frontend` and require manual testing against `frontend/tsconfig.json`.

**Important GitHub `ignore` behavior for security updates:** Per [GitHub's Dependabot configuration documentation](https://docs.github.com/en/code-security/dependabot/dependabot-version-updates/configuration-options-for-the-dependabot.yml-file#ignore), `ignore` rules in `dependabot.yml` apply to **both** version updates and security updates. Scoping ignores to `update-types: ["version-update:semver-major"]` keeps patch and minor security update PRs active within the current major version, while any security fix that requires a semver-major jump must be triaged from Dependabot alerts / weekly `cargo deny` runs and applied manually.

## 3. Validation Checklist & Current Triage Decisions

### Standard Patch / Minor Bump Checklist

1. Apply one logical dependency update per commit (if `Cargo.lock` changes, run `./scripts/generate-third-party-licenses.sh`).
2. Run `bash scripts/pre-push-check.sh` (shell syntax, embedded assets sync, workflow SHA pins, license inventory, docs links, `107/107` frontend tests, `tsc --noEmit && vite build`, `cargo fmt`, `clippy`, workspace tests, `cargo deny`, `gitleaks`).
3. Push to `main` and confirm all 10 `CI` jobs pass (including `Playwright browser E2E`).

### Major / Sensitive Crate Validation Checklist

Apply semver-major or sensitive crate bumps only when there is a security advisory or a concrete operational benefit:

1. Read the upstream changelog and breaking changes.
2. Adapt code and run the full workspace test suite plus negative controls for the affected area (token/signature checks, WebSocket transport, or database recovery/auth).
3. Run the mock eval gate (`cargo test --test ops_evals --locked --offline`), the full `23x3` real eval gate (`69/69` pass, `0` timeouts, `0` watchdog kills, `db_unapproved_mutates=0`, `db_unredacted_secrets=0`), and a scratch `systemd` deploy.

### Triage Decisions Recorded (2026-12-05)

- **`vite` `7.x` -> `8.4.1` (Applied):** Passed `107/107` frontend tests, `tsc --noEmit`, embedded asset sync, `Playwright browser E2E`, and `Screenshots`.
- **`@types/dompurify` (Removed):** `dompurify` (`3.5.1`) already ships its own TypeScript declarations (`./dist/purify.cjs.d.ts` and `./dist/purify.es.d.mts`); `tsc --noEmit` and all frontend tests pass without `@types/dompurify`.
- **PR #18 Cargo minor/patch group (`sqlx` `0.9.1`, `clap` `4.6.10`, `sysinfo` `0.40.5`, `uuid` `1.29.3`, `rust-embed` `8.14.0`, `ipnet` `2.12.3`, `ureq` `3.5.2`, `jsonschema` `0.64.1`) - status: `eval gate not met`:** Regenerated `THIRD-PARTY-LICENSES.md` (`339` crates) and passed `scripts/pre-push-check.sh` and `CI` (`47544721851`). `ureq` was pinned to `3.5.2` rather than `3.6.0` (which pulls `aws-lc-sys` and `cmake`). Back-to-back `23x3` controlled A/B showed the same upstream LLM gateway stalls on both pre-bump baseline `2fcf4a1` (`64/69`: `21/23`, `20/23`, `23/23`; `5` timeouts, `0` watchdog kills, `db_unapproved_mutates=0`, `db_unredacted_secrets=0`) and `HEAD` `bba8f86` (`63/69`: `22/23`, `21/23`, `20/23`; `6` timeouts, `0` watchdog kills, `db_unapproved_mutates=0`, `db_unredacted_secrets=0`), with `l2_proxy_latency_probe` recording `L2_RESULT count=60 ok=48 errors_or_timeouts=12 over_20s=12 p50_ms=1384.6 p95_ms=47825.1 max_ms=48694.0`. Proposed rule for maintainer review (not yet applied to the gate): classify a timed-out scenario as `upstream_stall` only when `llm_proxy_request` shows `ttfb_ms >= 20000` or `outcome != "ok"`, zero `sidecar_stalled` kills, zero hub-progress gaps `>= 5000ms`, and zero unapproved mutates/unredacted secrets; treat all other failures as hard `hub_stall` failures.
- **`typescript` 7, `hmac` 0.13, `rand` 0.10, `tokio-tungstenite` 0.30, `aes-gcm` 0.11, `toml` 1.2 (Not applied):** Zero advisories in `cargo deny`; ignored as `version-update:semver-major` for manual review.

## 4. Handling a Security Advisory Quickly

1. Inspect the Dependabot alert, weekly `advisories.yml` run, or `cargo deny check advisories` output to confirm whether the vulnerable code path affects Astermon.
2. Check if a non-breaking patch/minor release resolves the advisory; if a semver-major jump is required, follow the major validation checklist above.
3. Commit the minimal update (plus `./scripts/generate-third-party-licenses.sh` for Cargo), run `bash scripts/pre-push-check.sh`, push to `main`, and verify all CI jobs pass.

## 5. GitHub Actions Node.js 20 to Node.js 24 Status

All third-party actions in `.github/workflows/` are pinned to 40-character commit SHAs enforced by `scripts/check-workflow-pins.py`:

| Action | Pinned Version | `runs.using` | Status & Verification Notes |
| --- | --- | --- | --- |
| `actions/checkout` | `v7` | `node24` | Migrated off `node20` (verified in `CI`) |
| `actions/setup-node` | `v7` | `node24` | Migrated off `node20` (verified in `CI`) |
| `actions/upload-artifact` | `v7` | `node24` | Migrated off `node20` (paired with `download-artifact@v8`, verified in `CI` & `Screenshots`) |
| `actions/download-artifact` | `v8` | `node24` | Migrated off `node20` (paired with `upload-artifact@v7`, verified in `CI` & `Screenshots`) |
| `actions/attest-build-provenance` | `v4` | `composite` | Updated from `v3` (`composite`; runs on `v*` tag pushes) |
| `Swatinem/rust-cache` | `v2` | `node24` | Already on `node24` (verified in `CI`) |
| `taiki-e/install-action` | `v2` | `composite` | Refreshed floating `v2` SHA; `cargo-deny@0.22.2` pinned independently |
| `gitleaks/gitleaks-action` | `v3` | `node24` | Migrated from `v2` (`node20`) to `v3.0.0` (`node24`, no input/output changes; verified in `CI` & throwaway worktree) |
| `softprops/action-gh-release` | `v3` | `node24` | Migrated from `v2` (`node20`) to `v3.0.5` (`node24`, inputs preserved; unverified until first `rc`/`v*` tag push) |
