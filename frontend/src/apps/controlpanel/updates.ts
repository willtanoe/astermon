// Control Panel > Updates: read-only hub update status + approval-gated node updates and canary rollout.

import { clear, h } from "../../core/dom";
import { relativeTime } from "../../core/format";
import { confirmDialog } from "../../core/ui";
import {
  fetchFleetSummaries,
  getLatestNodeUpdate,
  getUpdateRollout,
  listOpsAudit,
  requestNodeSelfUpdate,
  startUpdateRollout,
  type FleetNodeSummary,
  type LatestNodeUpdateResponse,
  type OpsAuditRecord,
  type RolloutState,
} from "../ops/api";
import type { TabRenderContext } from "./common";
import { evaluateNodeUpdateEligibility, isVersionCompatibleWithHub, selfUpdateReadiness } from "./updates-logic";

interface HubUpdatesResponse {
  currentVersion: string;
  latestVersion: string | null;
  updateAvailable: boolean;
  releaseUrl?: string | null;
  checkedAt?: number | null;
  channel?: string;
}

export function renderUpdatesTab(tab: TabRenderContext): () => void {
  const { ctx, host } = tab;
  clear(host);

  let hubInfo: HubUpdatesResponse | null = null;
  let nodeMeta: LatestNodeUpdateResponse | null = null;
  let nodes: FleetNodeSummary[] = [];
  let rollout: RolloutState | null = null;
  let auditRows: OpsAuditRecord[] = [];
  let loading = true;
  let errorMsg: string | null = null;
  let includeUnknownInRollout = false;
  let disposed = false;

  const isAdmin = ctx.store.isAdmin();

  const openApprovals = () => {
    const globalApi = (window as unknown as { astermon?: { openApp?: (id: string, p?: Record<string, unknown>) => void } }).astermon;
    globalApi?.openApp?.("approvals");
  };

  const render = () => {
    if (disposed) return;
    clear(host);

    const header = h(
      "div",
      { class: "cp-section-head" },
      h("h2", { class: "cp-section-title" }, "Updates"),
      h("p", { class: "cp-section-desc" }, "Check hub releases (read-only) and manage approval-gated node updates."),
    );
    host.appendChild(header);

    if (loading && !hubInfo && nodes.length === 0) {
      host.appendChild(h("div", { class: "ops-empty" }, "Loading update status..."));
      return;
    }
    if (errorMsg) {
      host.appendChild(h("div", { class: "ops-banner ops-banner--error" }, errorMsg));
    }

    // 1. Hub Row (Read-only)
    const hubCur = hubInfo?.currentVersion || ctx.store.get().version || "unknown";
    const hubLatest = hubInfo?.latestVersion || nodeMeta?.release?.latestVersion || null;
    const hubOutdated = Boolean(hubInfo?.updateAvailable && hubLatest);
    const channel = hubInfo?.channel || nodeMeta?.channel || "stable";

    const hubCard = h(
      "section",
      { class: "ops-card cp-updates-hub" },
      h(
        "div",
        { class: "ops-item-top" },
        h("strong", {}, "Astermon Hub (Read-only)"),
        h("span", { class: "ops-pill" }, `Current: ${hubCur}`),
        h("span", { class: "ops-pill" }, `Latest (${channel}): ${hubLatest || "latest unknown"}`),
        hubInfo?.checkedAt ? h("span", { class: "ops-muted" }, `Checked ${relativeTime(hubInfo.checkedAt)}`) : "",
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            style: "margin-left:auto",
            onClick: () => void load(true),
          },
          "Check now",
        ),
      ),
    );
    if (hubInfo?.releaseUrl) {
      hubCard.appendChild(
        h(
          "div",
          { class: "ops-muted" },
          "Release notes: ",
          h("a", { href: hubInfo.releaseUrl, target: "_blank", rel: "noopener noreferrer" }, hubInfo.releaseUrl),
        ),
      );
    }
    if (hubOutdated && hubLatest) {
      const cleanVer = hubLatest.replace(/^v/, "");
      hubCard.append(
        h("div", { class: "ops-muted" }, "Newer hub release available. Run manually on the hub host (see docs/DEPLOY-HUB.md):"),
        h(
          "pre",
          { class: "ops-code" },
          `curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v${cleanVer}/install.sh" && sudo sh install.sh --version ${cleanVer}`,
        ),
      );
    }
    host.appendChild(hubCard);

    // 2. Compatibility warning if latest node release exceeds hub major.minor
    const latestNodeVer = nodeMeta?.release?.latestVersion ?? null;
    if (latestNodeVer) {
      const compat = isVersionCompatibleWithHub(hubCur, latestNodeVer);
      if (!compat.ok) {
        host.appendChild(h("div", { class: "ops-banner ops-banner--warn" }, compat.reason));
      }
    }

    // 3. Rollout banner / canary status
    if (rollout) {
      const rCard = h(
        "section",
        { class: "ops-card cp-rollout-card" },
        h(
          "div",
          { class: "ops-item-top" },
          h("strong", {}, `Canary Rollout (${rollout.targetVersion})`),
          h("span", { class: `ops-pill ${rollout.status === "stopped" ? "ops-pill--cancelled" : "ops-pill--ok"}` }, rollout.status),
          rollout.stopReason ? h("span", { class: "ops-muted" }, rollout.stopReason) : "",
        ),
      );
      for (const item of rollout.items) {
        rCard.appendChild(
          h(
            "div",
            { class: "ops-item-top" },
            h("span", {}, `${item.isCanary ? "[Canary] " : ""}${item.label}`),
            h("span", { class: "ops-pill" }, item.stage),
            item.reason ? h("span", { class: "ops-muted" }, item.reason) : "",
          ),
        );
      }
      host.appendChild(rCard);
    }

    // 4. Nodes Table + Update All Eligible button
    const eligibleIds = nodes
      .filter((n) =>
        evaluateNodeUpdateEligibility(n, hubCur, latestNodeVer, {
          includeUnknownHelper: includeUnknownInRollout,
        }).eligible,
      )
      .map((n) => n.nodeId);

    const hasUnknownHelperNode = nodes.some(
      (n) => selfUpdateReadiness(n).state === "unknown_helper",
    );

    const nodesSection = h("section", { class: "ops-card" });
    const topBar = h(
      "div",
      { class: "ops-item-top" },
      h("strong", {}, "Enrolled Nodes"),
      ...(isAdmin
        ? [
            ...(hasUnknownHelperNode
              ? [
                  h(
                    "label",
                    { class: "ops-muted small", style: "margin-left:auto; display:inline-flex; align-items:center; gap:6px; cursor:pointer;" },
                    h("input", {
                      type: "checkbox",
                      checked: includeUnknownInRollout,
                      onChange: (e: Event) => {
                        includeUnknownInRollout = (e.target as HTMLInputElement).checked;
                        render();
                      },
                    }),
                    "Include unknown-readiness nodes",
                  ),
                ]
              : []),
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-primary",
                style: hasUnknownHelperNode ? "" : "margin-left:auto",
                disabled: eligibleIds.length === 0,
                onClick: async () => {
                  try {
                    rollout = await startUpdateRollout(ctx.api, eligibleIds);
                    ctx.toast.success(`Created ${rollout.items.length} canary rollout approval(s). Review in Approvals.`);
                    render();
                  } catch (err) {
                    ctx.toast.error(err instanceof Error ? err.message : "Failed to start rollout");
                  }
                },
              },
              `Update All Eligible (${eligibleIds.length})`,
            ),
          ]
        : []),
    );
    nodesSection.appendChild(topBar);

    if (nodes.length === 0) {
      nodesSection.appendChild(h("div", { class: "ops-empty" }, "No enrolled nodes."));
    } else {
      const table = h("table", { class: "ops-table" });
      table.appendChild(
        h(
          "thead",
          {},
          h(
            "tr",
            {},
            h("th", {}, "Node"),
            h("th", {}, "Status"),
            h("th", {}, "Current"),
            h("th", {}, "Latest"),
            h("th", {}, "Self-Update"),
            h("th", {}, "Last Update"),
            h("th", {}, "Action"),
          ),
        ),
      );
      const tbody = h("tbody", {});
      for (const n of nodes) {
        const lastAud = auditRows.find(
          (a) => a.nodeId === n.nodeId && (a.tool === "node.self_update" || a.eventType.includes("self_update")),
        );
        const lastText = lastAud ? `${lastAud.status} (${relativeTime(lastAud.ts)})` : "never";
        const elig = evaluateNodeUpdateEligibility(n, hubCur, latestNodeVer);

        const actionCell = h("td", {});
        if (!isAdmin) {
          actionCell.appendChild(h("span", { class: "ops-muted" }, elig.reason || "Admin required"));
        } else if (elig.eligible) {
          actionCell.appendChild(
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-primary",
                onClick: async () => {
                  const arch = n.arch || "x86_64";
                  const cleanVer = (latestNodeVer || "").replace(/^v/, "");
                  if (elig.requiresConfirm) {
                    const ok = await confirmDialog({
                      title: `Confirm Update for ${n.label}`,
                      message:
                        `${n.label} does not report whether the self-update helper is installed. ` +
                        `If the helper is missing, the update fails safely and changes nothing. ` +
                        `To install the helper on the node first, run: ` +
                        `sudo bash install-node.sh --enable-self-update-only --tarball astermon-node-${cleanVer}-linux-${arch}.tar.gz`,
                      confirmLabel: "Request Update",
                    });
                    if (!ok) return;
                  }
                  try {
                    const res = await requestNodeSelfUpdate(
                      ctx.api,
                      n.nodeId,
                      latestNodeVer || "",
                      arch,
                    );
                    ctx.toast.success(`Update approval ${res.approvalId} created for ${n.label}`);
                    openApprovals();
                  } catch (err) {
                    ctx.toast.error(err instanceof Error ? err.message : "Failed to request update");
                  }
                },
              },
              "Request Update",
            ),
          );
        } else {
          actionCell.append(
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm",
                disabled: true,
                title: elig.reason || "",
              },
              "Unavailable",
            ),
            h("div", { class: "ops-muted small" }, elig.reason || ""),
          );
        }

        tbody.appendChild(
          h(
            "tr",
            { class: `ops-row ${n.status !== "online" ? "is-dimmed" : ""}`.trim() },
            h("td", {}, n.label),
            h("td", {}, n.status),
            h("td", {}, n.agentVersion || "not reported"),
            h("td", {}, latestNodeVer || "latest unknown"),
            h("td", {}, n.allowSelfUpdate === null ? "not reported" : selfUpdateReadiness(n).label),
            h("td", {}, lastText),
            actionCell,
          ),
        );
      }
      table.appendChild(tbody);
      nodesSection.appendChild(h("div", { class: "ops-table-wrap", tabIndex: -1 }, table));
    }
    host.appendChild(nodesSection);
  };

  const load = async (force = false) => {
    if (disposed) return;
    try {
      const [hubRes, nodeUpdRes, sumRes, roRes, audRes] = await Promise.all([
        ctx.api.get<HubUpdatesResponse>(`/api/system/updates${force ? "?force=1" : ""}`).catch(() => null),
        getLatestNodeUpdate(ctx.api, force).catch(() => null),
        fetchFleetSummaries(ctx.api, false).catch(() => ({ items: [] as FleetNodeSummary[] })),
        getUpdateRollout(ctx.api).catch(() => null),
        listOpsAudit(ctx.api, { tool: "node.self_update" }).catch(() => [] as OpsAuditRecord[]),
      ]);
      if (disposed) return;
      hubInfo = hubRes;
      nodeMeta = nodeUpdRes;
      nodes = sumRes.items ?? [];
      rollout = roRes;
      auditRows = audRes;
      loading = false;
      errorMsg = null;
      render();
    } catch (err) {
      if (disposed) return;
      loading = false;
      errorMsg = err instanceof Error ? err.message : "Failed to load updates";
      render();
    }
  };

  const unsubs = [
    ctx.events.on("ops.rollout", () => void load(false)),
    ctx.events.on("ops.approval", () => void load(false)),
    ctx.events.on("ops.fleet", () => void load(false)),
    ctx.events.on("ops.node", () => void load(false)),
  ];

  void load(false);

  return () => {
    disposed = true;
    for (const u of unsubs) u();
  };
}
