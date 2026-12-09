#!/usr/bin/env node
// Runner for all independent Playwright browser E2E suites.
// Runs each area suite with its own isolated hub, node, and mock server so one failure never hides another.

import { runApprovalsSuite } from "./e2e/approvals.mjs";
import { runAuditSuite } from "./e2e/audit.mjs";
import { runControlPanelUpdatesSuite } from "./e2e/control-panel-updates.mjs";
import { runDrawerSuite } from "./e2e/drawer.mjs";
import { runFleetSuite } from "./e2e/fleet.mjs";
import { runLayoutA11ySuite } from "./e2e/layout-a11y.mjs";
import { runMonitorSuite } from "./e2e/monitor.mjs";
import { runOpsAgentSuite } from "./e2e/ops-agent.mjs";
import { runScopeSuite } from "./e2e/scope.mjs";
import { runSettingsSecuritySuite } from "./e2e/settings-security.mjs";
import { runTokensSuite } from "./e2e/tokens.mjs";

const SUITES = [
  ["ops-agent", runOpsAgentSuite],
  ["tokens", runTokensSuite],
  ["fleet", runFleetSuite],
  ["monitor", runMonitorSuite],
  ["approvals", runApprovalsSuite],
  ["audit", runAuditSuite],
  ["scope", runScopeSuite],
  ["control-panel-updates", runControlPanelUpdatesSuite],
  ["settings-security", runSettingsSecuritySuite],
  ["drawer", runDrawerSuite],
  ["layout-a11y", runLayoutA11ySuite],
];

async function main() {
  const onlyArg = process.argv.find((a) => a.startsWith("--only="));
  const only = onlyArg ? onlyArg.slice("--only=".length) : null;
  const selected = only ? SUITES.filter(([name]) => name === only) : SUITES;
  if (selected.length === 0) {
    throw new Error(`Unknown --only suite '${only}'`);
  }

  let failed = 0;
  for (const [name, fn] of selected) {
    const t0 = Date.now();
    try {
      await fn();
      console.log(`[e2e] PASS ${name} (${Date.now() - t0}ms)`);
    } catch (err) {
      failed += 1;
      const msg = String(err?.message || err);
      console.error(`[e2e] FAIL ${name} (${Date.now() - t0}ms): ${msg}`);
      console.log(`::error::[${name}] ${msg.replace(/\n/g, " | ").slice(0, 800)}`);
    }
  }

  if (failed > 0) {
    console.error(`[e2e] ${failed}/${selected.length} suite(s) failed`);
    process.exit(1);
  }
  console.log(`PLAYWRIGHT E2E ALL ASSERTIONS PASSED (${selected.length}/${selected.length} suites)`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
