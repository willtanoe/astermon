import assert from "node:assert/strict";
import test from "node:test";

import { evaluateNodeUpdateEligibility, isVersionCompatibleWithHub, selfUpdateReadiness } from "../src/apps/controlpanel/updates-logic";
import { buildNodeInstallCommand } from "../src/apps/fleet/index";
import { computeFleetCounts, filterAndSortFleet, fullestMountLabel } from "../src/apps/fleet/logic";
import type { FleetNodeSummary } from "../src/apps/ops/api";
import {
  aggregateFleetSummaries,
  encodeScopeValue,
  formatAbsentMetric,
  formatAbsentMetric,
  getScope,
  parseScopeValue,
  resetScopeForTests,
  setScope,
  subscribeScope,
} from "../src/core/scope";

function makeNode(overrides: Partial<FleetNodeSummary> = {}): FleetNodeSummary {
  return {
    nodeId: "node_1",
    label: "web-01",
    status: "online",
    online: true,
    isLocal: false,
    sinceAt: 1000,
    agentVersion: "0.10.0",
    updateAvailable: false,
    latestVersion: "0.10.1",
    allowSelfUpdate: true,
    selfUpdateHelperReady: true,
    osShort: "Ubuntu 24.04",
    kernelShort: "6.8.0",
    arch: "x86_64",
    cores: 4,
    uptimeSecs: 3600,
    cpuPercent: 25.5,
    load1: 0.4,
    load5: 0.3,
    load15: 0.2,
    memUsedBytes: 1024 * 1024 * 1024,
    memTotalBytes: 4 * 1024 * 1024 * 1024,
    memUsedPercent: 25,
    swapUsedBytes: 0,
    swapTotalBytes: 1024 * 1024 * 1024,
    mounts: [{ mount: "/", usedBytes: null, totalBytes: null, usedPercent: 45 }],
    maxDiskPercent: 45,
    failedServiceCount: 0,
    failedServiceNames: [],
    lastSeenAt: 2000,
    enrolledAt: 1000,
    hubFingerprint: "abcdef",
    cachedAt: 2000,
    mutateEnabled: false,
    allowedToolsCount: 10,
    history: [],
    ...overrides,
  };
}

test("global scope defaults to fleet, parses/encodes, and notifies subscribers", () => {
  resetScopeForTests();
  assert.deepEqual(getScope(), { kind: "fleet" });
  assert.equal(encodeScopeValue(parseScopeValue("hub")), "hub");
  assert.deepEqual(parseScopeValue("node:n_abc"), { kind: "node", nodeId: "n_abc" });

  const seen: string[] = [];
  const unsub = subscribeScope((s) => seen.push(encodeScopeValue(s)));
  setScope({ kind: "node", nodeId: "n_abc" });
  setScope({ kind: "hub" });
  unsub();
  assert.deepEqual(seen, ["node:n_abc", "hub"]);
});

test("aggregateFleetSummaries handles offline nodes and absent telemetry without zeroing", () => {
  const n1 = makeNode({ nodeId: "n1", label: "web-1", cpuPercent: 40, memUsedPercent: 50, maxDiskPercent: 70 });
  const n2 = makeNode({
    nodeId: "n2",
    label: "old-agent",
    status: "offline",
    online: false,
    cpuPercent: null,
    memUsedBytes: null,
    memTotalBytes: null,
    memUsedPercent: null,
    mounts: null,
    maxDiskPercent: null,
    failedServiceCount: 2,
    updateAvailable: true,
  });
  const agg = aggregateFleetSummaries([n1, n2]);
  assert.equal(agg.onlineCount, 1);
  assert.equal(agg.offlineCount, 1);
  assert.equal(agg.updateAvailableCount, 1);
  assert.equal(agg.failedServiceNodesCount, 1);
  assert.equal(agg.avgCpuPercent, 40);
  assert.equal(agg.maxDiskPercent, 70);
  assert.equal(formatAbsentMetric(n2.cpuPercent, (v) => `${v}%`), "not reported by this agent version");
});

test("fleet filtering, sorting, counts, and fullestMountLabel work accurately", () => {
  const a = makeNode({ nodeId: "n1", label: "alpha", cpuPercent: 10, status: "online", updateAvailable: false, failedServiceCount: 0 });
  const b = makeNode({ nodeId: "n2", label: "beta", cpuPercent: 80, status: "offline", updateAvailable: true, failedServiceCount: 3, mounts: [{ mount: "/", usedBytes: null, totalBytes: null, usedPercent: 20 }, { mount: "/var", usedBytes: null, totalBytes: null, usedPercent: 91 }] });
  const counts = computeFleetCounts([a, b]);
  assert.deepEqual(counts, { online: 1, attention: 1, offline: 1, stale: 0, outdated: 1, failed: 1 });
  assert.equal(filterAndSortFleet([a, b], { filter: "failed", search: "", sortBy: "label", sortDir: "asc" }).length, 1);
  assert.equal(filterAndSortFleet([a, b], { filter: "all", search: "n2", sortBy: "label", sortDir: "asc" })[0]?.nodeId, "n2");
  assert.equal(filterAndSortFleet([a, b], { filter: "all", search: "", sortBy: "cpu", sortDir: "desc" })[0]?.nodeId, "n2");
  assert.equal(fullestMountLabel(b), "91% (/var)");
});

test("compatibility gating and update eligibility enforce hub-first ordering and disabled reasons", () => {
  assert.equal(isVersionCompatibleWithHub("0.10.1", "0.10.2").ok, true);
  const bad = isVersionCompatibleWithHub("0.10.1", "0.11.0");
  assert.equal(bad.ok, false);

  const disabled = makeNode({ updateAvailable: true, allowSelfUpdate: false });
  const el1 = evaluateNodeUpdateEligibility(disabled, "0.10.1", "0.10.2");
  assert.equal(el1.eligible, false);
  assert.match(el1.reason || "", /allow_self_update/i);

  const offline = makeNode({ status: "offline", online: false, updateAvailable: true, allowSelfUpdate: true });
  const el2 = evaluateNodeUpdateEligibility(offline, "0.10.1", "0.10.2");
  assert.equal(el2.eligible, false);
  assert.match(el2.reason || "", /offline/i);

  const eligible = makeNode({ updateAvailable: true, allowSelfUpdate: true, selfUpdateHelperReady: true });
  assert.equal(evaluateNodeUpdateEligibility(eligible, "0.10.1", "0.10.2").eligible, true);
  assert.equal(selfUpdateReadiness(eligible).label, "ready");

  const policyOff = makeNode({ updateAvailable: true, allowSelfUpdate: false, selfUpdateHelperReady: false });
  assert.equal(selfUpdateReadiness(policyOff).label, "policy flag off");
  assert.equal(evaluateNodeUpdateEligibility(policyOff, "0.10.1", "0.10.2").eligible, false);

  const helperMissing = makeNode({ updateAvailable: true, allowSelfUpdate: true, selfUpdateHelperReady: false });
  assert.equal(selfUpdateReadiness(helperMissing).label, "helper not installed");
  const hmElig = evaluateNodeUpdateEligibility(helperMissing, "0.10.1", "0.10.2");
  assert.equal(hmElig.eligible, false);
  assert.match(hmElig.reason || "", /helper not installed/i);

  const unknownHelper = makeNode({
    nodeId: "n_0101",
    agentVersion: "0.10.1",
    updateAvailable: true,
    allowSelfUpdate: true,
    selfUpdateHelperReady: null,
  });
  assert.equal(
    selfUpdateReadiness(unknownHelper).label,
    "helper status unknown (this agent version does not report it)",
  );
  const singleUnknown = evaluateNodeUpdateEligibility(unknownHelper, "0.10.1", "0.10.2");
  assert.equal(singleUnknown.eligible, true);
  assert.equal(singleUnknown.requiresConfirm, true);
  const rolloutDefaultUnknown = evaluateNodeUpdateEligibility(unknownHelper, "0.10.1", "0.10.2", {
    includeUnknownHelper: false,
  });
  assert.equal(rolloutDefaultUnknown.eligible, false);
  const rolloutIncludedUnknown = evaluateNodeUpdateEligibility(unknownHelper, "0.10.1", "0.10.2", {
    includeUnknownHelper: true,
  });
  assert.equal(rolloutIncludedUnknown.eligible, true);
});

test("buildNodeInstallCommand appends --enable-self-update before --token-stdin when checked", () => {
  const res = buildNodeInstallCommand({
    version: "0.10.1",
    hubUrl: "https://hub.example.com",
    token: "enr_abc",
    enableSelfUpdate: true,
  });
  assert.equal(res.kind, "release");
  assert.match(res.command, /--enable-self-update --token-stdin/);
});

test("0.10.1 agent payload without arch or swap formats absent fields uniformly", () => {
  const n0101 = makeNode({
    agentVersion: "0.10.1",
    arch: null,
    swapTotalBytes: null,
    swapUsedBytes: null,
    cpuPercent: 18,
    memUsedPercent: 42,
  });
  assert.equal(formatAbsentMetric(n0101.arch, (v) => v), "not reported by this agent version");
  assert.equal(formatAbsentMetric(n0101.swapTotalBytes, (v) => `${v} B`), "not reported by this agent version");
  assert.equal(formatAbsentMetric(n0101.swapUsedBytes, (v) => `${v} B`), "not reported by this agent version");
  assert.equal(formatAbsentMetric(n0101.cpuPercent, (v) => `${v}%`), "18%");
});

test("aggregateFleetSummaries counts outdated nodes across a mixed fleet using cachedLatestVersion", () => {
  const mixed = [
    makeNode({ nodeId: "n1", label: "web-01", agentVersion: "0.10.1", updateAvailable: false, latestVersion: null }),
    makeNode({ nodeId: "n2", label: "web-02", agentVersion: "0.10.2", updateAvailable: false, latestVersion: "0.10.2" }),
    makeNode({ nodeId: "n3", label: "db-01", agentVersion: "0.10.0", status: "offline", online: false, updateAvailable: false, latestVersion: null }),
    makeNode({ nodeId: "n4", label: "legacy", agentVersion: null, updateAvailable: false, latestVersion: null }),
  ];
  const aggWithoutCache = aggregateFleetSummaries(mixed);
  assert.equal(aggWithoutCache.updateAvailableCount, 0);

  const aggWithCache = aggregateFleetSummaries(mixed, "0.10.2");
  assert.equal(aggWithCache.updateAvailableCount, 2);
  assert.deepEqual(
    aggWithCache.attentionNodes.map((n) => n.nodeId),
    ["n1", "n3"],
  );
});
