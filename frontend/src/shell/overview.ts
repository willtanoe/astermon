// Read-only Fleet Overview landing view on the desktop.
// Every summary item links directly into the matching window with scope/filter preset.

import { fetchFleetSummaries, listApprovals, listOpsAudit, type FleetNodeSummary, type OpsApproval, type OpsAuditRecord } from "../apps/ops/api";
import type { ApiClient } from "../core/api";
import { h } from "../core/dom";
import { relativeTime } from "../core/format";
import { aggregateFleetSummaries, getScope, subscribeScope, type GlobalScope } from "../core/scope";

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
    class: "fleet-overview-card",
    ariaLabel: "Fleet Overview",
    dataset: { testid: "fleet-overview" },
  });

  let disposed = false;
  let summaries: FleetNodeSummary[] = [];
  let approvals: OpsApproval[] = [];
  let auditItems: OpsAuditRecord[] = [];
  let loading = true;
  let errorMsg: string | null = null;

  const render = () => {
    if (disposed) return;
    el.replaceChildren();
    const scope: GlobalScope = getScope();
    const scopedSummaries =
      scope.kind === "node"
        ? summaries.filter((n) => n.nodeId === scope.nodeId)
        : summaries;
    const agg = aggregateFleetSummaries(scopedSummaries);
    const pendingApprovals = approvals.filter((a) => {
      if (a.status !== "pending") return false;
      if (scope.kind === "node") return a.nodeId === scope.nodeId;
      return true;
    });
    const recentAudit = auditItems
      .filter((r) => (scope.kind === "node" ? r.nodeId === scope.nodeId : true))
      .slice(0, 5);

    const head = h(
      "div",
      { class: "fleet-overview-head" },
      h("strong", { class: "fleet-overview-title" }, scope.kind === "hub" ? "Fleet Overview (Hub selected)" : scope.kind === "node" ? `Fleet Overview (${scopedSummaries[0]?.label || scope.nodeId})` : "Fleet Overview"),
      h(
        "button",
        {
          type: "button",
          class: "btn btn-sm",
          onClick: () => void refresh(),
        },
        "Refresh",
      ),
    );
    el.appendChild(head);

    if (loading && summaries.length === 0) {
      el.appendChild(h("div", { class: "fleet-overview-muted" }, "Loading fleet overview..."));
      return;
    }
    if (errorMsg) {
      el.appendChild(h("div", { class: "fleet-overview-muted" }, errorMsg));
      return;
    }

    const statsRow = h(
      "div",
      { class: "fleet-overview-stats" },
      statLink(`${agg.onlineCount} online`, "is-ok", () => opts.onOpenApp("fleet", { filter: "online" })),
      statLink(`${agg.offlineCount} offline`, agg.offlineCount > 0 ? "is-warn" : "", () =>
        opts.onOpenApp("fleet", { filter: "offline" }),
      ),
      statLink(`${agg.staleCount} stale`, agg.staleCount > 0 ? "is-warn" : "", () =>
        opts.onOpenApp("fleet", { filter: "stale" }),
      ),
      statLink(`${agg.updateAvailableCount} updates`, agg.updateAvailableCount > 0 ? "is-info" : "", () =>
        opts.onOpenApp("controlpanel", { section: "updates" }),
      ),
      statLink(`${pendingApprovals.length} pending approvals`, pendingApprovals.length > 0 ? "is-warn" : "", () =>
        opts.onOpenApp("approvals", { scope: scope.kind === "node" ? scope.nodeId : "fleet" }),
      ),
    );
    el.appendChild(statsRow);

    const attentionEl = h("div", { class: "fleet-overview-section" }, h("div", { class: "fleet-overview-subtitle" }, "Needs Attention"));
    if (agg.attentionNodes.length === 0) {
      attentionEl.appendChild(h("div", { class: "fleet-overview-muted" }, "All visible nodes are healthy and up to date."));
    } else {
      const list = h("div", { class: "fleet-overview-list" });
      for (const n of agg.attentionNodes.slice(0, 5)) {
        const reasons: string[] = [];
        if (n.status !== "online") reasons.push(n.status);
        if ((n.failedServiceCount ?? 0) > 0) reasons.push(`${n.failedServiceCount} failed service(s)`);
        if ((n.maxDiskPercent ?? 0) >= 85) reasons.push(`disk ${n.maxDiskPercent}%`);
        if ((n.memUsedPercent ?? 0) >= 85) reasons.push(`mem ${(n.memUsedPercent ?? 0).toFixed(0)}%`);
        if (n.updateAvailable) reasons.push(`update ${n.latestVersion ?? "available"}`);
        const btn = h(
          "button",
          {
            type: "button",
            class: "fleet-overview-item",
            onClick: () =>
              opts.onOpenApp(
                n.updateAvailable && reasons.length === 1 ? "controlpanel" : "fleet",
                n.updateAvailable && reasons.length === 1 ? { section: "updates" } : { nodeId: n.nodeId },
              ),
          },
          h("span", { class: "fleet-overview-item-label" }, n.label),
          h("span", { class: "fleet-overview-item-meta" }, reasons.join(" | ")),
        );
        list.appendChild(btn);
      }
      attentionEl.appendChild(list);
    }
    el.appendChild(attentionEl);

    const activityEl = h("div", { class: "fleet-overview-section" }, h("div", { class: "fleet-overview-subtitle" }, "Recent Activity"));
    if (recentAudit.length === 0) {
      activityEl.appendChild(h("div", { class: "fleet-overview-muted" }, "No recent node activity."));
    } else {
      const list = h("div", { class: "fleet-overview-list" });
      for (const r of recentAudit) {
        list.appendChild(
          h(
            "button",
            {
              type: "button",
              class: "fleet-overview-item",
              onClick: () => opts.onOpenApp("audit", { nodeId: r.nodeId ?? "" }),
            },
            h("span", { class: "fleet-overview-item-label" }, `${r.eventType} (${r.status})`),
            h("span", { class: "fleet-overview-item-meta" }, `${r.nodeId || "hub"} | ${relativeTime(r.ts)}`),
          ),
        );
      }
      activityEl.appendChild(list);
    }
    el.appendChild(activityEl);
  };

  const refresh = async () => {
    if (disposed) return;
    try {
      const [sumRes, aprRes, audRes] = await Promise.all([
        fetchFleetSummaries(opts.api, false).catch(() => ({ items: [] as FleetNodeSummary[] })),
        listApprovals(opts.api).catch(() => [] as OpsApproval[]),
        listOpsAudit(opts.api, {}).catch(() => [] as OpsAuditRecord[]),
      ]);
      if (disposed) return;
      summaries = sumRes.items ?? [];
      approvals = aprRes;
      auditItems = audRes;
      loading = false;
      errorMsg = null;
      render();
    } catch (err) {
      if (disposed) return;
      loading = false;
      errorMsg = err instanceof Error ? err.message : "Failed to load fleet overview";
      render();
    }
  };

  const unsubs = [
    subscribeScope(() => render()),
    opts.events.on("ops.fleet", () => void refresh()),
    opts.events.on("ops.node", () => void refresh()),
    opts.events.on("ops.approval", () => void refresh()),
    opts.events.on("ops.run", () => void refresh()),
  ];

  void refresh();

  return {
    el,
    refresh,
    dispose() {
      disposed = true;
      for (const u of unsubs) u();
      el.remove();
    },
  };
}

function statLink(text: string, cls: string, onClick: () => void): HTMLElement {
  return h(
    "button",
    {
      type: "button",
      class: `fleet-overview-stat ${cls}`.trim(),
      onClick,
    },
    text,
  );
}
