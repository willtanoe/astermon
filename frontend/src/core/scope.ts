// Shared global scope store (Fleet, single node, or Hub) persisted per browser session.

import type { FleetNodeSummary } from "../apps/ops/api";

export type GlobalScope =
  | { kind: "fleet" }
  | { kind: "hub" }
  | { kind: "node"; nodeId: string };

const STORAGE_KEY = "astermon.global_scope.v1";

type ScopeListener = (scope: GlobalScope) => void;

const listeners = new Set<ScopeListener>();

export function encodeScopeValue(scope: GlobalScope): string {
  if (scope.kind === "node") return `node:${scope.nodeId}`;
  return scope.kind;
}

export function parseScopeValue(raw: string | null | undefined): GlobalScope {
  if (!raw || raw === "fleet") return { kind: "fleet" };
  if (raw === "hub") return { kind: "hub" };
  if (raw.startsWith("node:") && raw.length > 5) {
    return { kind: "node", nodeId: raw.slice(5) };
  }
  return { kind: "fleet" };
}

function readInitialScope(): GlobalScope {
  try {
    if (typeof window !== "undefined" && window.sessionStorage) {
      return parseScopeValue(window.sessionStorage.getItem(STORAGE_KEY));
    }
  } catch {
    // Ignore storage errors in sandboxed/test contexts.
  }
  return { kind: "fleet" };
}

let currentScope: GlobalScope = readInitialScope();

export function getScope(): GlobalScope {
  return currentScope;
}

export function setScope(next: GlobalScope): void {
  const same = encodeScopeValue(currentScope) === encodeScopeValue(next);
  currentScope = next;
  try {
    if (typeof window !== "undefined" && window.sessionStorage) {
      window.sessionStorage.setItem(STORAGE_KEY, encodeScopeValue(next));
    }
  } catch {
    // Ignore storage errors.
  }
  if (!same) {
    for (const fn of listeners) {
      try {
        fn(currentScope);
      } catch (err) {
        console.error("scope subscriber failed", err);
      }
    }
  }
}

export function subscribeScope(fn: ScopeListener): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export function resetScopeForTests(): void {
  currentScope = { kind: "fleet" };
  listeners.clear();
}

export function formatAbsentMetric<T>(
  value: T | null | undefined,
  format: (v: T) => string,
): string {
  if (value === null || value === undefined) {
    return "not reported by this agent version";
  }
  return format(value);
}

export interface FleetAggregation {
  totalNodes: number;
  onlineCount: number;
  offlineCount: number;
  staleCount: number;
  updateAvailableCount: number;
  failedServiceNodesCount: number;
  attentionNodes: FleetNodeSummary[];
  avgCpuPercent: number | null;
  memUsedBytes: number | null;
  memTotalBytes: number | null;
  memUsedPercent: number | null;
  maxDiskPercent: number | null;
  rankedByCpu: FleetNodeSummary[];
  rankedByMem: FleetNodeSummary[];
  rankedByDisk: FleetNodeSummary[];
}

export function isSemverNewer(candidate: string, current: string): boolean {
  const parse = (v: string): [number, number, number, number, number] | null => {
    const m = /^v?(\d+)\.(\d+)\.(\d+)(?:-rc(\d+))?$/.exec(v.trim());
    if (!m) return null;
    const rc = m[4] ? Number(m[4]) : 0;
    return [Number(m[1]), Number(m[2]), Number(m[3]), m[4] ? 0 : 1, rc];
  };
  const a = parse(candidate);
  const b = parse(current);
  if (!a || !b) return false;
  for (let i = 0; i < 5; i += 1) {
    const av = a[i] ?? 0;
    const bv = b[i] ?? 0;
    if (av !== bv) return av > bv;
  }
  return false;
}

export function isNodeUpdateAvailable(
  node: Pick<FleetNodeSummary, "agentVersion" | "updateAvailable" | "latestVersion">,
  cachedLatestVersion?: string | null,
): boolean {
  if (node.updateAvailable) return true;
  if (!cachedLatestVersion || !node.agentVersion) return false;
  return isSemverNewer(cachedLatestVersion, node.agentVersion);
}

export function aggregateFleetSummaries(
  items: FleetNodeSummary[],
  cachedLatestVersion?: string | null,
): FleetAggregation {
  let onlineCount = 0;
  let offlineCount = 0;
  let staleCount = 0;
  let updateAvailableCount = 0;
  let failedServiceNodesCount = 0;

  let cpuSum = 0;
  let cpuCount = 0;
  let memUsedSum = 0;
  let memTotalSum = 0;
  let hasMem = false;
  let maxDisk: number | null = null;
  const attentionNodes: FleetNodeSummary[] = [];

  for (const n of items) {
    if (n.status === "online") onlineCount++;
    else if (n.status === "stale") staleCount++;
    else offlineCount++;

    const hasUpdate = isNodeUpdateAvailable(n, cachedLatestVersion);
    if (hasUpdate) updateAvailableCount++;
    const hasFailed = (n.failedServiceCount ?? 0) > 0;
    if (hasFailed) failedServiceNodesCount++;

    if (typeof n.cpuPercent === "number") {
      cpuSum += n.cpuPercent;
      cpuCount++;
    }
    if (typeof n.memUsedBytes === "number" && typeof n.memTotalBytes === "number") {
      memUsedSum += n.memUsedBytes;
      memTotalSum += n.memTotalBytes;
      hasMem = true;
    }
    if (typeof n.maxDiskPercent === "number") {
      maxDisk = maxDisk === null ? n.maxDiskPercent : Math.max(maxDisk, n.maxDiskPercent);
    }

    const highDisk = (n.maxDiskPercent ?? 0) >= 85;
    const highMem = (n.memUsedPercent ?? 0) >= 85;
    if (hasFailed || highDisk || highMem || hasUpdate || n.status !== "online") {
      attentionNodes.push(n);
    }
  }

  const rankedByCpu = [...items].sort((a, b) => (b.cpuPercent ?? -1) - (a.cpuPercent ?? -1));
  const rankedByMem = [...items].sort((a, b) => (b.memUsedPercent ?? -1) - (a.memUsedPercent ?? -1));
  const rankedByDisk = [...items].sort((a, b) => (b.maxDiskPercent ?? -1) - (a.maxDiskPercent ?? -1));

  return {
    totalNodes: items.length,
    onlineCount,
    offlineCount,
    staleCount,
    updateAvailableCount,
    failedServiceNodesCount,
    attentionNodes,
    avgCpuPercent: cpuCount > 0 ? Math.round((cpuSum / cpuCount) * 10) / 10 : null,
    memUsedBytes: hasMem ? memUsedSum : null,
    memTotalBytes: hasMem ? memTotalSum : null,
    memUsedPercent: hasMem && memTotalSum > 0 ? Math.round((memUsedSum / memTotalSum) * 1000) / 10 : null,
    maxDiskPercent: maxDisk,
    rankedByCpu,
    rankedByMem,
    rankedByDisk,
  };
}
