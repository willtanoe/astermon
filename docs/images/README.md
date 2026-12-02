# Astermon Screenshots

Headless Chromium is not installed on this minimal AlmaLinux 10 server (installing `chromium` via `dnf` requires 229 GUI/X11/Mesa RPMs, 324 MB download). Once captured on a workstation or CI runner with a browser (`1440x900`, clean demo fixture data only — no real hostnames, IPs, or user data), place the PNGs in `docs/images/`:

- `desktop.png` — Desktop shell with taskbar and app launcher
- `fleet-status.png` — Fleet window showing node list and categorized service status panel
- `agent-chat.png` — Single-chat Ops Agent with scope selector and inline approval card
- `approvals.png` — Approvals queue window
- `ops-audit.png` — Hash-chained Ops Audit log and integrity verification
- `security-panel.png` — Control Panel Security & Hardening settings
- `resource-monitor.png` — Live Resource Monitor
