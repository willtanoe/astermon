# Astermon Visual Assets

## Committed Diagram

- [architecture.svg](architecture.svg) - Hub, OpenCode sidecar, and outbound WSS node-agent topology (embedded in [README.md](../../README.md)).

## Automated 1440x900 Screenshots

The 7 clean demo UI screenshots in this directory are generated automatically by `scripts/capture-screenshots.mjs` using synthetic demo data (`web-01`, `db-01`, `edge-01`) and scanned against secret and private-IP patterns:

- **Committed PNGs:** [screenshots.yml](../../.github/workflows/screenshots.yml) runs on `push` to `main` (when `frontend/**`, `scripts/capture-screenshots.mjs`, or `.github/workflows/screenshots.yml` changes) and on `workflow_dispatch`, optimizes every PNG with `pngquant` and `optipng` (`< 300 KB` each, `1440x900`), and commits updates to `docs/images/*.png` as `github-actions[bot]`.
- **CI Verification:** The `Screenshots (1440x900)` job in [ci.yml](../../.github/workflows/ci.yml) captures and verifies all 7 screenshots on every run and uploads them as the `screenshots` artifact.
- **How to regenerate:** In GitHub, open **Actions > Screenshots > Run workflow** (`workflow_dispatch`), or locally with Playwright installed run `ASTERMON_SCREENSHOT_DIR=docs/images node scripts/capture-screenshots.mjs`.

| Filename | View |
| --- | --- |
| [`desktop.png`](desktop.png) | Signed-in Astermon desktop shell |
| [`fleet-status.png`](fleet-status.png) | Fleet nodes, enrollment command, and status view |
| [`agent-chat.png`](agent-chat.png) | Ops Agent chat with inline approval card |
| [`approvals.png`](approvals.png) | Approvals queue |
| [`ops-audit.png`](ops-audit.png) | Hash-chained Ops Audit log and verification banner |
| [`security-panel.png`](security-panel.png) | Control Panel Security section |
| [`resource-monitor.png`](resource-monitor.png) | Resource Monitor live telemetry |
