// Pure filtering, sorting, and formatting helpers for the Fleet window.

import type { FleetNodeSummary } from "../ops/api";

export type FleetFilter = "all" | "online" | "attention" | "offline" | "stale" | "outdated" | "failed";

export type FleetSortField =
  | "label"
  | "status"
  | "agentVersion"
  | "os"
  | "cpu"
  | "memory"
  | "disk"
  | "failed"
  | "uptime"
  | "lastSeen";

export interface FleetQueryState {
  filter: FleetFilter;
  search: string;
  sortBy: FleetSortField;
  sortDir: "asc" | "desc";
}

export interface FleetHeaderCounts {
  online: number;
  attention: number;
  offline: number;
  stale: number;
  outdated: number;
  failed: number;
}

export function isNodeAttention(n: FleetNodeSummary): boolean {
  if (n.status === "stale") return true;
  if ((n.failedServiceCount ?? 0) > 0) return true;
  const ms = n.metricStatuses;
  if (!ms) return false;
  return [ms.cpu, ms.memory, ms.swap, ms.disk, ms.load].some(
    (s) => s?.status === "warning" || s?.status === "critical",
  );
}

export function computeFleetCounts(items: FleetNodeSummary[]): FleetHeaderCounts {
  let online = 0;
  let attention = 0;
  let offline = 0;
  let stale = 0;
  let outdated = 0;
  let failed = 0;
  for (const n of items) {
    if (n.status === "online") online += 1;
    else if (n.status === "stale") stale += 1;
    else offline += 1;
    if (isNodeAttention(n)) attention += 1;
    if (n.updateAvailable) outdated += 1;
    if ((n.failedServiceCount ?? 0) > 0) failed += 1;
  }
  return { online, attention, offline, stale, outdated, failed };
}

export function filterAndSortFleet(
  items: FleetNodeSummary[],
  query: FleetQueryState,
): FleetNodeSummary[] {
  const q = query.search.trim().toLowerCase();
  const filtered = items.filter((n) => {
    if (query.filter === "online" && n.status !== "online") return false;
    if (query.filter === "attention" && !isNodeAttention(n)) return false;
    if (query.filter === "offline" && n.status !== "offline") return false;
    if (query.filter === "stale" && n.status !== "stale") return false;
    if (query.filter === "outdated" && !n.updateAvailable) return false;
    if (query.filter === "failed" && (n.failedServiceCount ?? 0) <= 0) return false;
    if (q) {
      const hay = `${n.label} ${n.nodeId}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  const dir = query.sortDir === "asc" ? 1 : -1;
  return [...filtered].sort((a, b) => {
    switch (query.sortBy) {
      case "label":
        return a.label.localeCompare(b.label) * dir;
      case "status":
        return a.status.localeCompare(b.status) * dir;
      case "agentVersion":
        return (a.agentVersion ?? "").localeCompare(b.agentVersion ?? "") * dir;
      case "os":
        return (a.osShort ?? "").localeCompare(b.osShort ?? "") * dir;
      case "cpu":
        return ((a.cpuPercent ?? -1) - (b.cpuPercent ?? -1)) * dir;
      case "memory":
        return ((a.memUsedPercent ?? -1) - (b.memUsedPercent ?? -1)) * dir;
      case "disk":
        return ((a.maxDiskPercent ?? -1) - (b.maxDiskPercent ?? -1)) * dir;
      case "failed":
        return ((a.failedServiceCount ?? -1) - (b.failedServiceCount ?? -1)) * dir;
      case "uptime":
        return ((a.uptimeSecs ?? -1) - (b.uptimeSecs ?? -1)) * dir;
      case "lastSeen":
        return ((a.lastSeenAt ?? 0) - (b.lastSeenAt ?? 0)) * dir;
    }
  });
}

export function fullestMountLabel(node: FleetNodeSummary): string {
  if (!node.mounts || node.mounts.length === 0) {
    return node.maxDiskPercent !== null ? `${node.maxDiskPercent}%` : "not reported";
  }
  let best = node.mounts[0]!;
  for (const m of node.mounts) {
    if ((m.usedPercent ?? -1) > (best.usedPercent ?? -1)) {
      best = m;
    }
  }
  const pct = best.usedPercent !== null ? `${best.usedPercent.toFixed(0)}%` : "?";
  return `${pct} (${best.mount})`;
}
