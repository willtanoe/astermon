# Astermon Documentation Index

## Getting Started and Deployment

- [../README.md](../README.md) - Overview, architecture diagram, quick start, and supported platforms
- [DEPLOY-HUB.md](DEPLOY-HUB.md) - Deploying the Astermon Hub and OpenCode `2.4.3` sidecar on Linux (`systemd`)
- [NODE-DEPLOY.md](NODE-DEPLOY.md) - Installing, configuring, and revoking the static `astermon-node` agent
- [CONNECTING-NODES.md](CONNECTING-NODES.md) - Enrollment, Ed25519 challenge-response, WSS lifecycle, and clock sync
- [TROUBLESHOOTING.md](TROUBLESHOOTING.md) - Symptom-to-fix table and `journalctl` log commands
- [CONFIGURATION.md](CONFIGURATION.md) - Configuration file keys, `ASTERMON_*` environment variables, and defaults

## Operations, Releases, and Security

- [OPS-RUNBOOK.md](OPS-RUNBOOK.md) - Day-2 operations, audit chain verification, backup/restore, and expected `doctor` warnings
- [RELEASING.md](RELEASING.md) - Release dry-run, tagging, checksums, provenance verification, and rollback
- [step0-spec.md](step0-spec.md) - Hub-Agent protocol, security boundaries, and tool policy specification
- [ARCHITECTURE.md](ARCHITECTURE.md) - Internal crate and module architecture
- [API.md](API.md) - HTTP/SSE/WSS API reference

## Reports and Compliance

- [reports/FINAL-REPORT.md](reports/FINAL-REPORT.md) - Final implementation and verification report
- [reports/FEATURE-AUDIT.md](reports/FEATURE-AUDIT.md) - Stage 2 feature audit and dead-code cleanup
- [reports/CLEANUP.md](reports/CLEANUP.md) - Disk cleanup and dependency audit
- [PROGRESS.md](PROGRESS.md) - Stage-by-stage implementation checklist
- [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md) - Generated third-party crate license inventory
