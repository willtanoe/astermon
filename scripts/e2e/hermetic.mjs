// Shared hermetic node environment for E2E suites.
//
// The node's service_restart runs `systemctl` by name resolved through PATH
// (crates/astermon-node/src/tools.rs:338, run_argv -> Command::new("systemctl")).
// Every spawned node must therefore get a PATH whose first entry is a directory
// holding a fake systemctl, so no suite can ever reach the host's real one.

import fs from "node:fs";
import path from "node:path";

// Create (or refresh) a fake systemctl in `binDir` that records each call to
// `logPath` and exits with `exitCode` (0 by default).
export function makeSystemctlShim(binDir, logPath, exitCode = 0) {
  fs.mkdirSync(binDir, { recursive: true });
  fs.writeFileSync(
    path.join(binDir, "systemctl"),
    [
      "#!/usr/bin/env bash",
      "# Deterministic systemctl for E2E; records each call.",
      `printf '%s\\n' "$*" >> ${JSON.stringify(logPath)}`,
      `exit ${exitCode}`,
      "",
    ].join("\n"),
    { mode: 0o755 },
  );
}

// Env for a spawned node: the shim directory is FIRST on PATH.
export function nodeEnvWithShim(binDir) {
  return { ...process.env, PATH: `${binDir}:${process.env.PATH ?? ""}` };
}
