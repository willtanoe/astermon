# Releasing Astermon

This guide explains how to prepare, verify, and publish a release using `scripts/release.sh`.

## 1. Preconditions

`scripts/release.sh <VERSION>` refuses to run unless all of the following are true:

- `<VERSION>` matches `X.Y.Z` or `X.Y.Z-rcN` (`N >= 1`) and is strictly higher than the current version in `Cargo.toml`.
- `CHANGELOG.md` already has a `## [<VERSION>] - YYYY-MM-DD` section (verified with `scripts/changelog-section.sh <VERSION>`).
- The git working tree is completely clean (`git status --porcelain` is empty).
- The current branch is `main` and `HEAD` equals `origin/main` after `git fetch origin main --tags`.
- Neither a local tag `v<VERSION>` nor a remote tag `v<VERSION>` on `origin` exists.

If `CHANGELOG.md` does not yet have a section for `<VERSION>`, insert a draft from `git log` and stop so you can edit and commit it:

```bash
./scripts/release.sh --scaffold-changelog 0.10.1
```

## 2. Dry Run

Preview all version updates and checks (including `CHANGELOG.md` verification) without modifying any files, commits, or tags:

```bash
./scripts/release.sh --dry-run 0.10.1
```

## 3. Cut the Release Locally (No Push)

Bump versions across `Cargo.toml`, `crates/*/Cargo.toml`, `Cargo.lock`, `docs/NODE-DEPLOY.md`, and `docs/DEPLOY-HUB.md` (plus `frontend/package.json` if it tracks the workspace version), regenerate `docs/THIRD-PARTY-LICENSES.md`, run `scripts/pre-push-check.sh`, commit `release: v<VERSION>`, and create an annotated tag `v<VERSION>`:

```bash
./scripts/release.sh 0.10.1
```

The script prints the exact push command:

```bash
git push origin main v0.10.1
```

To commit, tag, and push in one step after all checks pass, pass `--push`:

```bash
./scripts/release.sh --push 0.10.1
```

Pushing `v<VERSION>` triggers `.github/workflows/release.yml`, which builds `x86_64` and `aarch64` binaries/tarballs, generates build provenance attestations, publishes the GitHub Release, and verifies the published assets.

## 4. Release Assets Required for Node Self-Updates

For hub-managed `node.self_update` to discover, verify, and apply a release:

- The release must be a non-draft GitHub Release tagged `v<VERSION>` (`X.Y.Z` for `stable`, or `X.Y.Z-rcN` for `rc`; commits and `main` are never accepted).
- The release assets must include `SHA256SUMS` and `astermon-node-<VERSION>-linux-x86_64.tar.gz` / `astermon-node-<VERSION>-linux-aarch64.tar.gz`.
- Each tarball must contain a static musl `astermon-node` binary whose `--version` output matches `<VERSION>` and is strictly higher than the node's running version.
- **Update trust root:** Hub-managed updates trust GitHub Releases + `SHA256SUMS` from the same release, protected by GitHub tag protection and repository 2FA (the hub does not verify Sigstore attestations automatically).
- **Hub-first compatibility rule:** Because **Control Panel > Updates** blocks `node.self_update` when a target node release has a higher `major.minor` version than the running hub, always upgrade the hub before rolling out a new `major.minor` node release.
