# Astermon Visual Assets

## Committed Diagram

- [architecture.svg](architecture.svg) - Hub, OpenCode sidecar, and outbound WSS node-agent topology (embedded in [README.md](../../README.md)).

## Automated 1440x900 Screenshots (CI Artifact)

The 7 clean demo UI screenshots are generated automatically on every `main` push by `scripts/capture-screenshots.mjs` inside the `Screenshots (1440x900)` job of [ci.yml](../../.github/workflows/ci.yml) using synthetic demo data (`web-01`, `db-01`, `edge-01`), scanned against secret and private-IP patterns, and uploaded as the `screenshots` workflow artifact:

| Filename | View |
| --- | --- |
| `desktop.png` | Signed-in Astermon desktop shell |
| `fleet-status.png` | Fleet nodes and status view |
| `agent-chat.png` | Ops Agent chat with inline approval card |
| `approvals.png` | Approvals queue |
| `ops-audit.png` | Hash-chained Ops Audit log |
| `security-panel.png` | Control Panel Security section |
| `resource-monitor.png` | Resource Monitor live telemetry |
