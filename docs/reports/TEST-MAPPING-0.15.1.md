# Test Mapping for 0.15.1

## `tests/api_e2e.rs`

| Old assertion | New assertion | Reason |
| --- | --- | --- |
| `body["upgradeDocs"].contains("redeploy-hub.sh")` | `body["status"] == "never_checked"` and `body["upgradeDocs"]` contains `install.sh`, `SHA256SUMS`, `--dry-run`, `/usr/local/bin/astermon-hub` | Hub upgrade instructions were updated to document the checksum-verified `install.sh --dry-run` flow and full `/usr/local/bin/astermon-hub` path. |
