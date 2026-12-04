# Dependency & GitHub Actions Runtime Policy

## GitHub Actions Node.js 20 Deprecation Notes

GitHub Actions is deprecating the `node20` runner runtime in favor of `node24`. All third-party actions in `.github/workflows/` are currently pinned to 40-character commit SHAs for stability (no version bumps were performed as part of the release smoke-test fix); the table below records each pinned action's current runtime and the upstream version that runs on `node24`:

| Action | Pinned Tag | Current `runs.using` | Upstream `node24` Version | Notes |
| --- | --- | --- | --- | --- |
| `actions/checkout` | `v4` | `node20` | `v5` / `v6` (`node24`) | Triggers Node.js 20 deprecation warning on `v4` |
| `actions/setup-node` | `v4` | `node20` | `v5` / `v6` (`node24`) | Triggers Node.js 20 deprecation warning on `v4` |
| `actions/upload-artifact` | `v4` | `node20` | `v6` (`node24`) | `v5` still uses `node20`; `v6` uses `node24` |
| `actions/download-artifact` | `v4` | `node20` | `v7` / `v8` (`node24`) | `v5` and `v6` still use `node20`; `v7`/`v8` use `node24` |
| `actions/attest-build-provenance` | `v2` | `composite` | `v3` (`composite`) | Composite action (delegates to internal steps) |
| `Swatinem/rust-cache` | `v2` | `node24` | `v2` (`node24`) | Already on `node24` |
| `gitleaks/gitleaks-action` | `v2` | `node20` | `v2` (no `node24` release yet) | Triggers Node.js 20 deprecation warning on `v2` |
| `taiki-e/install-action` | `v2` | `composite` | `v2` (`composite`) | Composite shell action |
| `softprops/action-gh-release` | `v2` | `node20` | `v2` (no `node24` release yet) | Triggers Node.js 20 deprecation warning on `v2` |

Weekly Dependabot updates are configured in [`.github/dependabot.yml`](../.github/dependabot.yml) for `github-actions`, `cargo`, and `npm` (`/frontend`).
