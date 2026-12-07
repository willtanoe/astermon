// Attention-First Fleet Overview (#/overview).

import {
  fetchFleetSummaries,
  getLatestNodeUpdate,
  listApprovals,
  listOpsAudit,
  type FleetNodeSummary,
  type OpsApproval,
  type OpsAuditRecord,
} from "../apps/ops/api";
import type { ApiClient } from "../core/api";
import { h } from "../core/dom";
import { formatDuration, relativeTime } from "../core/format";
import {
  aggregateFleetSummaries,
  getScope,
  isNodeUpdateAvailable,
  setScope,
  subscribeScope,
  type GlobalScope,
} from "../core/scope";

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

interface HubHealthSummary {
  status: string;
  version: string;
  uptimeSecs: number;
  dbOk: boolean;
  sseClientCount: number;
  issues?: string[];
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

export function createFleetOverview(opts: FleetOverviewOptions): FleetOverviewHandle {
  const el = h("section", {
    class: "fleet-overview-app ops-app",
    ariaLabel: "Fleet Overview",
    dataset: { testid: "fleet-overview" },
  });

  let disposed = false;
  let summaries: FleetNodeSummary[] = [];
  let approvals: OpsApproval[] = [];
  let auditItems: OpsAuditRecord[] = [];
  let attention: AttentionSnapshot | null = null;
  let hubHealth: HubHealthSummary | null = null;
  let cachedLatestVersion: string | null = null;
  let loading = true;
  let errorMsg: string | null = null;

  const render = () => {
    if (disposed) return;
    el.replaceChildren();
    const scope: GlobalScope = getScope();

    if (scope.kind === "hub") {
      const hasLocal = summaries.some((n) => n.isLocal);
      const localNode = summaries.find((n) => n.isLocal);
      const header = h(
        "div",
        { class: "ops-header" },
        h("h2", {}, "HUB OVERVIEW"),
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: () => setScope({ kind: "fleet" }),
          },
          "Back to Fleet",
        ),
      );
      const cards = h(
        "div",
        { class: "fleet-ov-grid" },
        ovCard(
          "Hub Process",
          hubHealth ? hubHealth.status.toUpperCase() : "Loading",
          hubHealth
            ? `v${hubHealth.version} | Uptime ${formatDuration(hubHealth.uptimeSecs)}`
            : "Checking Hub health",
          () => opts.onOpenApp("hub"),
        ),
        ovCard(
          "Control Plane",
          hubHealth?.dbOk ? "SQLite OK" : "Check Hub",
          hubHealth ? `${hubHealth.sseClientCount} SSE client(s)` : "",
          () => opts.onOpenApp("hub"),
        ),
      );
      const localMsg = hasLocal && localNode
        ? h(
            "div",
            { class: "ops-card" },
            h("p", {}, `Co-located node '${localNode.label}' is enrolled (${localNode.status}).`),
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-primary",
                onClick: () => opts.onOpenApp("monitor", { nodeId: localNode.nodeId }),
              },
              "Open Local Node Monitor",
            ),
          )
        : h(
            "div",
            { class: "ops-banner ops-banner--info" },
            "Hub machine metrics unavailable: enroll the local node agent to monitor this host.",
          );
      el.append(header, cards, localMsg);
      return;
    }

    const scopedSummaries =
      scope.kind === "node"
        ? summaries.filter((n) => n.nodeId === scope.nodeId)
        : summaries;
    const agg = aggregateFleetSummaries(scopedSummaries);
    const pendingApprovals = approvals.filter(
      (a) => a.status === "pending" && (scope.kind !== "node" || a.nodeId === scope.nodeId),
    );
    const outdatedCount = scopedSummaries.filter((n) =>
      isNodeUpdateAvailable(n, cachedLatestVersion),
    ).length;

    const scopedItems = (attention?.items ?? []).filter(
      (i) => scope.kind !== "node" || i.nodeId === scope.nodeId,
    );
    const critCount = scopedItems.filter((i) => i.severity === "critical").length;
    const warnCount = scopedItems.filter((i) => i.severity === "warning").length;

    const headerTitle =
      scope.kind === "node"
        ? `NODE OVERVIEW: ${scopedSummaries[0]?.label ?? scope.nodeId}`
        : "FLEET OVERVIEW";
    const header = h(
      "div",
      { class: "ops-header" },
      h("h2", {}, headerTitle),
      scope.kind === "node"
        ? h(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              onClick: () => setScope({ kind: "fleet" }),
            },
            "Back to Fleet",
          )
        : null,
    );

    if (loading && summaries.length === 0) {
      el.append(header, h("div", { class: "ops-empty" }, "Loading fleet overview..."));
      return;
    }

    if (errorMsg && summaries.length === 0) {
      el.append(
        header,
        h("div", { class: "ops-banner ops-banner--err" }, errorMsg),
      );
      return;
    }

    const kpiStrip = h(
      "div",
      { class: "fleet-ov-grid" },
      ovCard(
        "NODES",
        `${agg.onlineCount} / ${agg.totalNodes} online`,
        `${agg.offlineCount} offline${agg.staleCount > 0 ? ` | ${agg.staleCount} stale` : ""}`,
        () => opts.onOpenApp("fleet"),
      ),
      ovCard(
        "ATTENTION",
        `${critCount} critical`,
        `${warnCount} warning`,
        () => opts.onOpenApp("fleet"),
      ),
      ovCard(
        "APPROVALS",
        `${pendingApprovals.length} pending`,
        pendingApprovals[0]?.expiresAt
          ? `Expires ${relativeTime(pendingApprovals[0].expiresAt)}`
          : "None awaiting decision",
        () =>
          opts.onOpenApp(
            "approvals",
            scope.kind === "node" ? { nodeId: scope.nodeId } : undefined,
          ),
      ),
      ovCard(
        "UPDATES",
        `Hub: ${hubHealth?.status ?? "ok"}`,
        `Nodes: ${outdatedCount} outdated`,
        () => opts.onOpenApp("fleet", { tab: "updates" }),
      ),
    );

    const attnSection = h(
      "section",
      { class: "ops-section" },
      h("h3", {}, "NEEDS ATTENTION"),
    );

    if (scopedItems.length === 0) {
      attnSection.append(
        h("div", { class: "ops-card ops-empty-ok" }, "All clear. No active fleet alerts or pending actions."),
      );
    } else {
      for (const item of scopedItems) {
        const actions: HTMLElement[] = [];
        if (item.kind === "approval") {
          actions.push(
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-primary",
                onClick: () => opts.onOpenApp("approvals", { nodeId: item.nodeId }),
              },
              "Review & Decide",
            ),
          );
        } else if (item.kind === "node_update") {
          actions.push(
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm",
                onClick: () => opts.onOpenApp("fleet", { tab: "updates" }),
              },
              "Open Fleet Node Updates",
            ),
          );
        } else {
          actions.push(
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-primary",
                onClick: () => opts.onOpenApp("monitor", { nodeId: item.nodeId }),
              },
              "Open Monitor",
            ),
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm",
                onClick: () => opts.onOpenApp("agent", { nodeId: item.nodeId }),
              },
              "Ask Ops Agent",
            ),
          );
        }
        attnSection.append(
          h(
            "article",
            { class: `ops-card ops-attn-card ops-attn--${item.severity}` },
            h(
              "div",
              { class: "ops-card-head" },
              h(
                "span",
                { class: `ops-pill ops-pill--${item.severity}` },
                item.severity.toUpperCase(),
              ),
              h("strong", {}, item.title),
            ),
            h(
              "div",
              { class: "ops-muted" },
              `${item.detail} | ${item.threshold}${item.lastSeenAt ? ` | ${relativeTime(item.lastSeenAt)}` : ""}`,
            ),
            h("div", { class: "ops-card-actions" }, ...actions),
          ),
        );
      }
    }

    const recentSection = h(
      "section",
      { class: "ops-section" },
      h("h3", {}, "RECENT ACTIVITY"),
    );
    const scopedAudit = auditItems
      .filter((a) => scope.kind !== "node" || a.nodeId === scope.nodeId)
      .slice(0, 5);
    if (scopedAudit.length === 0) {
      recentSection.append(h("div", { class: "ops-muted" }, "No recent audit events."));
    } else {
      const list = h("div", { class: "ops-card" });
      for (const row of scopedAudit) {
        list.append(
          h(
            "div",
            { class: "ops-activity-row" },
            h("span", { class: "ops-muted" }, relativeTime(row.ts)),
            h("span", { class: "ops-node-badge" }, row.nodeId || "hub"),
            h("span", {}, `${row.eventType}${row.tool ? `: ${row.tool}` : ""} (${row.status})`),
          ),
        );
      }
      recentSection.append(list);
    }

    el.append(header, kpiStrip, attnSection, recentSection);
  };

  function ovCard(title: string, value: string, sub: string, onClick: () => void): HTMLElement {
    return h(
      "button",
      {
        type: "button",
        class: "fleet-ov-card",
        onClick,
      },
      h("div", { class: "fleet-ov-title" }, title),
      h("div", { class: "fleet-ov-value" }, value),
      h("div", { class: "fleet-ov-sub" }, sub),
    );
  }

  const refresh = async (): Promise<void> => {
    try {
      const [fleetRes, attnRes, apprRes, auditRes, latestRes, healthRes] = await Promise.all([
        fetchFleetSummaries(opts.api, false),
        opts.api.get<AttentionSnapshot>("/api/ops/attention").catch(() => null),
        listApprovals(opts.api, "pending").catch(() => []),
        listOpsAudit(opts.api, {}).catch(() => [] as OpsAuditRecord[]),
        getLatestNodeUpdate(opts.api).catch(() => null),
        opts.api.get<HubHealthSummary>("/api/hub/health").catch(() => null),
      ]);
      if (disposed) return;
      summaries = fleetRes.items ?? [];
      attention = attnRes;
      approvals = apprRes;
      auditItems = auditRes ?? [];
      cachedLatestVersion = fleetRes.latestVersion ?? latestRes?.release?.latestVersion ?? null;
      hubHealth = healthRes;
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

  const offScope = subscribeScope(() => render());
  const offFleet = opts.events.on("ops.fleet", () => void refresh());
  const offAttn = opts.events.on("ops.attention", () => void refresh());
  const offAppr = opts.events.on("ops.approval", () => void refresh());
  const timer = window.setInterval(() => void refresh(), 30_000);
  void refresh();

  return {
    el,
    refresh,
    dispose() {
      disposed = true;
      offScope();
      offFleet();
      offAttn();
      offAppr();
      window.clearInterval(timer);
    },
  };
}
