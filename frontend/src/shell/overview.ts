// Attention-First Fleet Overview (#/overview).

import {
  fetchFleetSummaries,
  listApprovals,
  listOpsAudit,
  type FleetNodeSummary,
  type OpsApproval,
  type OpsAuditRecord,
} from "../apps/ops/api";
import type { ApiClient } from "../core/api";
import { h } from "../core/dom";
import { relativeTime } from "../core/format";
import { aggregateFleetSummaries } from "../core/scope";
import {
  card,
  emptyState,
  noticeBanner,
  pageHeader,
  sectionBlock,
  skeletonBlock,
  statTile,
  statusPill,
} from "../ui/primitives";
import { renderRadialGauge, type GaugeStatus } from "../ui/radial-gauge";

export interface AttentionItem {
  id: string;
  severity: "critical" | "warning" | "action" | "info";
  kind: string;
  nodeId: string;
  nodeLabel: string;
  title: string;
  detail: string;
  threshold: string;
  route: string;
  lastSeenAt?: number | null;
}

export interface AttentionSnapshot {
  generatedAt: number;
  counts: { critical: number; warning: number; action: number; info: number };
  items: AttentionItem[];
}

export interface FleetOverviewOptions {
  api: ApiClient;
  events: { on: (kind: string, fn: (ev: unknown) => void) => () => void };
  onOpenApp: (appId: string, params?: Record<string, unknown>) => void;
}

export interface FleetOverviewHandle {
  el: HTMLElement;
  refresh: () => Promise<void>;
  dispose: () => void;
}

const SEVERITY_ORDER: Record<AttentionItem["severity"], number> = {
  critical: 0,
  warning: 1,
  action: 2,
  info: 3,
};

// Mini gauge row for one node in the Overview resources strip. Every status is
// read from the backend metricStatuses; the frontend does not re-evaluate
// thresholds.
function overviewNodeGauges(node: FleetNodeSummary): HTMLElement {
  const ms = node.metricStatuses;
  const fallback: GaugeStatus =
    node.status === "offline" ? "offline" : node.status === "stale" ? "stale" : "unknown";
  const statusFor = (key: "cpu" | "memory" | "disk"): GaugeStatus => {
    const entry = ms?.[key];
    if (entry?.status === "ok") return "ok";
    if (entry?.status === "warning") return "warning";
    if (entry?.status === "critical") return "critical";
    if (entry?.status === "stale") return "stale";
    return fallback;
  };
  const gauges = h("div", { class: "overview-node-gauges" });
  const diskValue = node.maxDiskPercent;
  const specs: Array<{ label: string; value: number | null; unit: string; key: "cpu" | "memory" | "disk"; subtitle?: string }> = [
    { label: "CPU", value: node.cpuPercent ?? null, unit: "%", key: "cpu" },
    {
      label: "Memory",
      value: node.memUsedPercent ?? null,
      unit: "%",
      key: "memory",
    },
    {
      label: "Disk",
      value: diskValue ?? null,
      unit: "%",
      key: "disk",
      subtitle: node.worstMount ?? undefined,
    },
  ];
  for (const spec of specs) {
    gauges.append(
      renderRadialGauge({
        label: spec.label,
        value: spec.value,
        unit: spec.unit,
        subtitle: spec.subtitle ?? (spec.value === null ? "No data" : undefined),
        statusOverride: statusFor(spec.key),
        nodeStatus: node.status === "offline" || node.status === "stale" ? node.status : undefined,
      }),
    );
  }
  return h(
    "div",
    { class: "overview-node-card" },
    h(
      "button",
      {
        type: "button",
        class: "overview-node-title",
        onClick: () => optsOnNode(node.nodeId),
      },
      h("span", { class: "overview-node-label" }, node.label),
      statusPill({
        status: node.status === "online" ? "online" : node.status === "stale" ? "stale" : "offline",
        label: node.status,
      }),
    ),
    gauges,
  );
}

function optsOnNode(nodeId: string): void {
  window.location.hash = `#/nodes/${encodeURIComponent(nodeId)}/monitor`;
}

export function createFleetOverview(opts: FleetOverviewOptions): FleetOverviewHandle {
  const el = h("section", {
    class: "fleet-overview-app ops-app",
    ariaLabel: "Overview",
    dataset: { testid: "fleet-overview" },
  });

  let disposed = false;
  let summaries: FleetNodeSummary[] = [];
  let approvals: OpsApproval[] = [];
  let auditItems: OpsAuditRecord[] = [];
  let attention: AttentionSnapshot | null = null;
  let loading = true;
  let errorMsg: string | null = null;

  const render = () => {
    if (disposed) return;
    el.replaceChildren();

    const header = pageHeader({
      title: "Overview",
      badge: statusPill({ status: "neutral", label: "Fleet" }),
      subtitle: "Fleet health, prioritized attention items, and recent control-plane activity.",
      actions: [
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: () => opts.onOpenApp("fleet"),
          },
          "View Fleet",
        ),
      ],
    });

    if (loading && summaries.length === 0) {
      el.append(header, skeletonBlock(4));
      return;
    }

    if (errorMsg && summaries.length === 0) {
      el.append(
        header,
        noticeBanner({
          kind: "danger",
          message: errorMsg,
          action: h(
            "button",
            { type: "button", class: "btn btn-sm", onClick: () => void refresh() },
            "Retry",
          ),
        }),
      );
      return;
    }

    const agg = aggregateFleetSummaries(summaries);
    const pendingApprovals = approvals.filter((a) => a.status === "pending");
    const sortedItems = [...(attention?.items ?? [])].sort(
      (a, b) => SEVERITY_ORDER[a.severity] - SEVERITY_ORDER[b.severity],
    );
    const attentionNodeCount = new Set(
      sortedItems.filter((i) => i.severity === "critical" || i.severity === "warning").map((i) => i.nodeId),
    ).size;

    const kpiStrip = h(
      "div",
      { class: "ui-stat-grid" },
      statTile({
        label: "Online Nodes",
        value: String(agg.onlineCount),
        detail: `${agg.totalNodes} enrolled in fleet`,
        tooltip: "Nodes with a recent signed heartbeat within the online window.",
        tone: agg.onlineCount > 0 ? "ok" : "neutral",
        onClick: () => opts.onOpenApp("fleet"),
      }),
      statTile({
        label: "Needs Attention",
        value: String(attentionNodeCount),
        detail: `${sortedItems.length} active item${sortedItems.length === 1 ? "" : "s"}`,
        tooltip: "Nodes reporting threshold warnings, critical resource usage, or stale heartbeats.",
        tone: attentionNodeCount > 0 ? "warning" : "ok",
        onClick: () => opts.onOpenApp("fleet"),
      }),
      statTile({
        label: "Offline Nodes",
        value: String(agg.offlineCount),
        detail: agg.staleCount > 0 ? `${agg.staleCount} stale` : "No stale heartbeats",
        tooltip: "Nodes that missed heartbeats beyond the offline threshold.",
        tone: agg.offlineCount > 0 ? "critical" : "ok",
        onClick: () => opts.onOpenApp("fleet"),
      }),
      statTile({
        label: "Pending Approvals",
        value: String(pendingApprovals.length),
        detail: pendingApprovals[0]?.expiresAt
          ? `Next expires ${relativeTime(pendingApprovals[0].expiresAt)}`
          : "None awaiting decision",
        tooltip: "Mutating Ops Agent actions waiting for human admin approval.",
        tone: pendingApprovals.length > 0 ? "warning" : "neutral",
        onClick: () => opts.onOpenApp("approvals"),
      }),
    );

    const resourcesSection = sectionBlock({
      title: "Fleet resources",
      description: "CPU, memory and worst-mount disk per node. Status comes from the hub attention engine.",
      body: [
        summaries.length === 0
          ? emptyState({
              title: "No nodes enrolled",
              detail: "Enroll a node from Fleet to see live resource gauges.",
            })
          : h(
              "div",
              { class: "overview-resource-strip" },
              ...summaries.map((node) => overviewNodeGauges(node)),
            ),
      ],
    });

    const attnBody: HTMLElement[] = [];    if (sortedItems.length === 0) {
      attnBody.push(
        emptyState({
          title: "All clear",
          detail: "No active fleet alerts, stale nodes, or pending approvals.",
        }),
      );
    } else {
      for (const item of sortedItems) {
        const pillTone =
          item.severity === "critical"
            ? "critical"
            : item.severity === "warning"
              ? "warning"
              : item.severity === "action"
                ? "info"
                : "neutral";
        const actionBtn =
          item.kind === "approval"
            ? h(
                "button",
                {
                  type: "button",
                  class: "btn btn-sm btn-primary",
                  onClick: () => opts.onOpenApp("approvals", { nodeId: item.nodeId }),
                },
                "Review Approval",
              )
            : item.kind === "node_update"
              ? h(
                  "button",
                  {
                    type: "button",
                    class: "btn btn-sm",
                    onClick: () => opts.onOpenApp("fleet", { tab: "updates" }),
                  },
                  "Open Updates",
                )
              : h(
                  "button",
                  {
                    type: "button",
                    class: "btn btn-sm btn-primary",
                    onClick: () => opts.onOpenApp("monitor", { nodeId: item.nodeId }),
                  },
                  "Inspect Node",
                );

        attnBody.push(
          card({
            title: item.title,
            badge: statusPill({ status: pillTone, label: item.severity }),
            actions: [actionBtn],
            body: [
              h(
                "p",
                { class: "ops-muted" },
                `${item.detail} | Rule: ${item.threshold}${item.lastSeenAt ? ` | Seen ${relativeTime(item.lastSeenAt)}` : ""}`,
              ),
            ],
          }),
        );
      }
    }

    const attnSection = sectionBlock({
      title: "Attention",
      description: "Sorted by severity with plain-language reasons and direct actions.",
      body: attnBody,
    });

    const recentAudit = auditItems.slice(0, 6);
    const recentSection = sectionBlock({
      title: "Recent Activity",
      description: "Latest audited actions across the fleet and hub.",
      actions: [
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: () => opts.onOpenApp("audit"),
          },
          "Full Audit Log",
        ),
      ],
      body: [
        recentAudit.length === 0
          ? emptyState({ title: "No recent activity", detail: "Audited events will appear here." })
          : card({
              body: recentAudit.map((row) =>
                h(
                  "div",
                  { class: "ops-activity-row" },
                  h("span", { class: "ops-muted" }, relativeTime(row.ts)),
                  statusPill({ status: "neutral", label: row.nodeId || "hub" }),
                  h("span", {}, `${row.eventType}${row.tool ? `: ${row.tool}` : ""} (${row.status})`),
                ),
              ),
            }),
      ],
    });

    el.append(header, kpiStrip, resourcesSection, attnSection, recentSection);
  };

  const refresh = async (): Promise<void> => {
    try {
      const [fleetRes, attnRes, apprRes, auditRes] = await Promise.all([
        fetchFleetSummaries(opts.api, false),
        opts.api.get<AttentionSnapshot>("/api/ops/attention").catch(() => null),
        listApprovals(opts.api, "pending").catch(() => []),
        listOpsAudit(opts.api, {}).catch(() => [] as OpsAuditRecord[]),
      ]);
      if (disposed) return;
      summaries = fleetRes.items ?? [];
      attention = attnRes;
      approvals = apprRes;
      auditItems = auditRes ?? [];
      loading = false;
      errorMsg = null;
      render();
    } catch (err) {
      if (disposed) return;
      loading = false;
      errorMsg = err instanceof Error ? err.message : "Failed to load overview";
      render();
    }
  };

  const offFleet = opts.events.on("ops.fleet", () => void refresh());
  const offAttn = opts.events.on("ops.attention", () => void refresh());
  const offAppr = opts.events.on("ops.approval", () => void refresh());
  void refresh();

  return {
    el,
    refresh,
    dispose() {
      disposed = true;
      offFleet();
      offAttn();
      offAppr();
    },
  };
}
