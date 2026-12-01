import test from "node:test";
import assert from "node:assert/strict";
import {
  formatArgsSummary,
  formatCountdown,
  isTerminalRunStatus,
  shortHash,
} from "../src/apps/ops/api";
import { findApp, isAppAllowed } from "../src/apps/registry";
import type { Permissions } from "../src/core/types";

test("Ops UI formatting helpers handle hashes, countdowns, args, and terminal states", () => {
  assert.equal(shortHash(null), "—");
  assert.equal(shortHash("abcdef1234567890", 8), "abcdef12…");
  assert.equal(formatCountdown(10_000, 10_000), "Expired");
  assert.equal(formatCountdown(130_000, 10_000), "2m 0s");
  assert.equal(formatCountdown(45_000, 10_000), "35s");
  assert.equal(formatArgsSummary({ unit: "nginx.service" }), '{\n  "unit": "nginx.service"\n}');

  assert.equal(isTerminalRunStatus("completed"), true);
  assert.equal(isTerminalRunStatus("cancelled"), true);
  assert.equal(isTerminalRunStatus("running"), false);
  assert.equal(isTerminalRunStatus("waiting_approval"), false);
});

test("Ops Hub apps are registered and respect permission gating", () => {
  for (const id of ["agent", "approvals", "fleet", "audit"]) {
    assert.ok(findApp(id), `expected app '${id}' in registry`);
  }

  const deniedPerms: Permissions = {
    apps: {
      agent: { allowed: false, readOnly: false },
      approvals: { allowed: true, readOnly: false },
      fleet: { allowed: false, readOnly: false },
      audit: { allowed: true, readOnly: true },
    },
  };

  assert.equal(isAppAllowed("agent", deniedPerms, false), false);
  assert.equal(isAppAllowed("approvals", deniedPerms, false), true);
  assert.equal(isAppAllowed("fleet", deniedPerms, false), false);
  assert.equal(isAppAllowed("audit", deniedPerms, false), true);
  // Admin always sees allowed installed apps
  assert.equal(isAppAllowed("agent", deniedPerms, true), true);
});
