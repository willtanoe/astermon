# Releasing Astermon

This document covers the end-to-end release procedure for Astermon (`astermon` hub + static `astermon-node` agent).

## 1. Version Bump & Pre-Flight

1. Update the workspace/crate version in `Cargo.toml` and `crates/astermon-node/Cargo.toml` (keep them in lockstep).
2. Move release notes from `[Unreleased]` into a `## [X.Y.Z] - YYYY-MM-DD` section in [CHANGELOG.md](../CHANGELOG.md) (verified by `scripts/changelog-section.sh X.Y.Z`).
3. Refresh generated inventories if dependencies changed:

   ```bash
   ./scripts/generate-third-party-licenses.sh
   ```

4. Run the full local pre-push gate on `main`:

   ```bash
   bash scripts/pre-push-check.sh
   ```

5. Commit and push to `main`, and confirm all 9 jobs on [ci.yml](../.github/workflows/ci.yml) pass.

## 2. Dry-Run Verification (Before Tagging)

Trigger [release.yml](../.github/workflows/release.yml) via `workflow_dispatch` on `main` with `dry_run: true` (the default):

- **GitHub UI:** **Actions → Release → Run workflow → Branch: `main` → `dry_run: true`**.
- **GitHub CLI:**

  ```bash
  gh workflow run release.yml --ref main -f dry_run=true
  ```

What the dry run executes:

- Resolves the version from `Cargo.toml` (or `inputs.version`) and builds release notes.
- Builds `frontend/dist` and native release binaries on `ubuntu-22.04` (`x86_64`) and `ubuntu-24.04-arm` (`aarch64`), including static musl `astermon-node` tarballs.
- Verifies `SHA256SUMS`, the hub GLIBC symbol floor (`GLIBC_2.35` on `x86_64`, `GLIBC_2.39` on `aarch64`), and zero `GLIBC_` symbols inside both `astermon-node` tarballs.
- Generates and verifies Sigstore build-provenance attestations (`gh attestation verify`).
- Runs `verify-install-node`, which installs the `x86_64` tarball with `deploy/install-node.sh` against a temporary hub using the `SHA256SUMS` checksum and proves a tampered tarball aborts with nothing installed.
- Uploads `release-artifacts` to the workflow run only. **No tag, GitHub Release, or public release asset is ever created from `workflow_dispatch`.**

## 3. Tag & Publish

A real GitHub Release is **only** published on a `v*` tag push:

```bash
git tag -s vX.Y.Z -m "Astermon vX.Y.Z"
git push origin vX.Y.Z
```

### Published Assets

| Asset | Purpose |
| --- | --- |
| `astermon-linux-x86_64` | Hub binary (`x86_64`, `GLIBC_2.35+`, embedded frontend) |
| `astermon-linux-aarch64` | Hub binary (`aarch64`, `GLIBC_2.39+`, embedded frontend) |
| `astermon-node-X.Y.Z-linux-x86_64.tar.gz` | Static musl node agent tarball (`x86_64`, zero GLIBC deps) |
| `astermon-node-X.Y.Z-linux-aarch64.tar.gz` | Static musl node agent tarball (`aarch64`, zero GLIBC deps) |
| `SHA256SUMS` | SHA-256 checksums for all release assets |
| `install.sh` | Hub installer pinned to `vX.Y.Z` |
| `uninstall.sh` | Hub uninstaller |
| `astermon.toml.example` | Reference configuration file |

## 4. Verifying Checksums & Provenance Attestations

Operators and downstream scripts verify downloaded assets before installing:

```bash
sha256sum --check --strict SHA256SUMS

gh attestation verify astermon-linux-x86_64 --repo willtanoe/astermon
gh attestation verify astermon-linux-aarch64 --repo willtanoe/astermon
gh attestation verify astermon-node-X.Y.Z-linux-x86_64.tar.gz --repo willtanoe/astermon
gh attestation verify astermon-node-X.Y.Z-linux-aarch64.tar.gz --repo willtanoe/astermon
gh attestation verify SHA256SUMS --repo willtanoe/astermon
```

`deploy/install-node.sh` verifies the node tarball SHA-256 checksum (`--sha256`, `.sha256`, or `SHA256SUMS`) before creating users, extracting files, or installing systemd units.

## 5. Rolling Back a Bad Release

1. **GitHub Release:** Never overwrite or re-push an existing `vX.Y.Z` tag (to preserve attestation integrity and checksum immutability). Mark the broken GitHub Release as pre-release/deprecated (or delete the release/draft), fix the issue on `main`, and cut a new patch tag `vX.Y.(Z+1)`.
2. **Deployed Hub & Nodes:** Restore the previous `astermon` binary to `/usr/local/bin/astermon` (and previous `astermon-node` to `/opt/astermon-node/astermon-node` if needed), verify `astermon doctor`, and restart the units:

   ```bash
   sudo systemctl restart astermon-opencode-sidecar.service astermon.service astermon-node.service
   ```

   For OpenCode sidecar rollback details, see [OPS-RUNBOOK.md](OPS-RUNBOOK.md).

## 6. CI Trust Model

All GitHub Actions workflows default to `permissions: contents: read`, pin third-party actions to full 40-character commit SHAs, and isolate privileged tokens from jobs that run package managers or repository scripts:

- **CI (`ci.yml`):** Every job runs with `contents: read` (plus `pull-requests: read` on `security` for gitleaks). No CI job can push commits, create releases, or mint provenance attestations.
- **Screenshots (`screenshots.yml`):** Split into `capture` (`contents: read`, `persist-credentials: false`, runs `npm`, `cargo`, Playwright, and `pngquant`) and `commit` (`contents: write`, runs no `npm`/`cargo`/repository scripts, validates exact 7 PNG filenames/signatures/`1440x900`/`< 300 KB`, and commits only `docs/images/*.png` on `main` pushes).
- **Release (`release.yml`):** `prepare`, `frontend`, `build`, `assemble`, and `verify-install-node` all run with `contents: read` only. Only `release` holds `contents: write`, `id-token: write`, and `attestations: write`, runs no repository code or `actions/checkout`, re-verifies `SHA256SUMS`, and only attests and publishes on `refs/tags/v*` pushes (`workflow_dispatch` with `dry_run=true` is an attest-less rehearsal).

Recommended GitHub repository security settings:

- **Workflow permissions:** Read repository contents and packages permissions (`contents: read` default).
- **Fork pull requests:** Require approval for all outside collaborators before running workflows.
- **Secret scanning:** Enable secret scanning and push protection.
- **Dependabot:** Enable Dependabot alerts and security updates (complementing `.github/dependabot.yml` for `github-actions`, `cargo`, and `npm`).
- **Tag protection:** Protect `v*` tags so only maintainers/release automation can create or delete release tags.
