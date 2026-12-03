# Astermon Screenshots

Headless Chromium is not installed on minimal headless servers. You can obtain the 7 `1440x900` demo screenshots in either of two ways:

1. **From GitHub Actions (recommended on headless hosts):**
   Open the latest `CI` run on `main` (or trigger `workflow_dispatch`), download the `screenshots` artifact, and unzip the PNGs into `docs/images/`.
2. **Locally on Linux/macOS with Playwright Chromium installed:**
   ```bash
   npm --prefix frontend ci
   npm --prefix frontend run build
   cargo build --release --locked -p astermon
   npx playwright install chromium
   npm --prefix frontend run screenshots
   ```

Expected files in `docs/images/` (all generated from clean demo data — `demo` user, `web-01`, `db-01`, `edge-01` — with zero secrets or private IPs):

- `desktop.png` — Desktop shell with taskbar and app launcher
- `fleet-status.png` — Fleet window showing node list and categorized service status panel
- `agent-chat.png` — Single-chat Ops Agent with scope selector, tool call, and inline approval card
- `approvals.png` — Approvals queue window
- `ops-audit.png` — Hash-chained Ops Audit log and integrity verification
- `security-panel.png` — Control Panel Security & Hardening settings
- `resource-monitor.png` — Live Resource Monitor
