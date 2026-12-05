# Dependency & GitHub Actions Policy

## 1. Dependabot Grouping & Schedule

[`.github/dependabot.yml`](../.github/dependabot.yml) configures automated dependency PRs with `open-pull-requests-limit: 3` per ecosystem:

| Ecosystem | Directory | Schedule | Grouping | Labels |
| --- | --- | --- | --- | --- |
| `github-actions` | `/` | Weekly | All actions in `github-actions` | `dependencies`, `github-actions` |
| `cargo` | `/` | Monthly | `minor` and `patch` in `cargo-minor-and-patch` | `dependencies`, `rust` |
| `npm` | `/frontend` | Monthly | `minor` and `patch` in `npm-minor-and-patch` | `dependencies`, `frontend` |

Note: Cargo Dependabot PRs update `Cargo.lock` without regenerating [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md), so CI's `Third-party license inventory is up to date` check fails on them until `./scripts/generate-third-party-licenses.sh` is run when rebasing or merging.

## 2. Manual-Review Major Updates & Security Update Behavior

Semver-major updates for the following dependencies are ignored in `dependabot.yml` (`update-types: ["version-update:semver-major"]`) and upgraded only by hand after review:

- **Crypto & auth (`hmac`, `sha2`, `ed25519-dalek`, `rand`, `argon2`, `rustls`):** Envelope signing, action hashes, enrollment tokens, and password hashing depend on exact trait/API and wire-format stability.
- **Transport & database (`tokio-tungstenite`, `sqlx`):** Node WebSocket framing and SQLite migration/query behavior require manual integration verification.
- **Frontend compiler (`typescript`):** Major compiler releases (such as `typescript` 7) can break `tsc --noEmit` in `/frontend` and require manual testing against `frontend/tsconfig.json`.

**Important GitHub `ignore` behavior for security updates:** Per [GitHub's Dependabot configuration documentation](https://docs.github.com/en/code-security/dependabot/dependabot-version-updates/configuration-options-for-the-dependabot.yml-file#ignore), `ignore` rules in `dependabot.yml` apply to **both** version updates and security updates. Scoping ignores to `update-types: ["version-update:semver-major"]` keeps patch and minor security update PRs active within the current major version, while any security fix that requires a semver-major jump must be triaged from Dependabot alerts and applied manually.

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

- **`vite` `7.x` -> `8.4.0` (Applied):** Passed `107/107` frontend tests, `tsc --noEmit`, embedded asset sync, and `Playwright browser E2E` (`CI` run `47529125579`), while reducing bundle sizes (`index.html` `5.64 kB` -> `4.14 kB`, CSS `226.62 kB` -> `221.33 kB`, JS `519.33 kB` -> `509.94 kB`).
- **`typescript` `5.9.3` -> `7.0.2` (Not applied):** Fails `tsc --noEmit` in `Frontend build`; revisit when TypeScript 7 stabilizes and is validated manually against `/frontend`.
- **`hmac` (`0.12.1` -> `0.13.0`), `rand` (`0.9.5` -> `0.10.x`), `tokio-tungstenite` (`0.29.0` -> `0.30.0`), `sqlx` (`0.9.0` -> `0.9.1`), `sysinfo` (`0.40.1` -> `0.40.5`) (Postponed):** `cargo deny` reports zero advisories; `hmac` 0.13 and `rand` 0.10 break Rust compilation (`Clippy` / build failures), and `tokio-tungstenite` 0.30, `sqlx` 0.9.1, and `sysinfo` 0.40.5 offer no security advisory or needed feature here. Revisit on the monthly schedule or if an advisory is published.

## 4. Handling a Security Advisory Quickly

1. Inspect the Dependabot alert or `cargo deny check advisories` output to confirm whether the vulnerable code path affects Astermon.
2. Check if a non-breaking patch/minor release resolves the advisory; if a semver-major jump is required, follow the major validation checklist above.
3. Commit the minimal update (plus `./scripts/generate-third-party-licenses.sh` for Cargo), run `bash scripts/pre-push-check.sh`, push to `main`, and verify all CI jobs pass.

## 5. GitHub Actions Node.js 20 to Node.js 24 Status

All third-party actions in `.github/workflows/` are pinned to 40-character commit SHAs enforced by `scripts/check-workflow-pins.py`:

| Action | Pinned Version | `runs.using` | Status & Revisit Condition |
| --- | --- | --- | --- |
| `actions/checkout` | `v6` | `node24` | Migrated off `node20` |
| `actions/setup-node` | `v6` | `node24` | Migrated off `node20` |
| `actions/upload-artifact` | `v6` | `node24` | Migrated off `node20` (paired with `download-artifact@v8`) |
| `actions/download-artifact` | `v8` | `node24` | Migrated off `node20` (paired with `upload-artifact@v6`) |
| `actions/attest-build-provenance` | `v3` | `composite` | Updated from `v2` (`composite`) |
| `Swatinem/rust-cache` | `v2` | `node24` | Already on `node24` |
| `taiki-e/install-action` | `v2` | `composite` | Composite shell action |
| `gitleaks/gitleaks-action` | `v2` | `node20` | Left pinned on `v2` per policy; revisit when evaluating `v3` (`node24`) |
| `softprops/action-gh-release` | `v2` | `node20` | Left pinned on `v2`; no `node24` release yet, revisit when upstream publishes a `node24` release |
