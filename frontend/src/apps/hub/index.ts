// Hub Health & Updates screen (#/hub).
// Strictly Hub process and control-plane health only (no host OS/CPU/disk/mem metrics).

import { h } from "../../core/dom";
import { formatBytes, formatDuration, relativeTime } from "../../core/format";
import type { AppContext, AppDefinition } from "../../core/app";
import { banner, emptyBlock, loadingBlock } from "../../components/states";
import { fetchFleetSummaries, type FleetNodeSummary } from "../ops/api";

interface HubHealthResponse {
  status: "ok" | "degraded" | string;
  version: string;
  commit?: string;
  uptimeSecs: number;
  dbOk: boolean;
  dbSizeBytes: number;
  walSizeBytes: number;
  rollupsPaused: boolean;
  retentionDays: number;
  sseClientCount: number;
  sidecar?: {
    configured: boolean;
    reachable: boolean;
    model?: string;
    lastError?: string | null;
  };
  issues?: string[];
}

export type HubReleaseStatus =
  | "up_to_date"
  | "update_available"
  | "check_failed"
  | "never_checked";

export interface SystemUpdatesResponse {
  currentVersion: string;
  commit?: string;
  status?: HubReleaseStatus;
  updateAvailable: boolean;
  latest?: {
    version: string;
    tag?: string;
    publishedAt?: string;
    url?: string;
  } | null;
  checkError?: string | null;
  lastSuccessfulCheckAt?: number | null;
  lastAttemptAt?: number | null;
  nextAllowedAt?: number | null;
  upgradeDocs?: string;
}

export interface HubReleasePresentation {
  status: HubReleaseStatus;
  pillText: string;
  pillClass: string;
  summaryText: string;
  errorText: string | null;
}

export function describeHubReleaseState(updates: SystemUpdatesResponse): HubReleasePresentation {
  const status: HubReleaseStatus =
    updates.status ??
    (updates.checkError
      ? "check_failed"
      : !updates.latest
        ? "never_checked"
        : updates.updateAvailable
          ? "update_available"
          : "up_to_date");

  const commitSuffix = updates.commit ? ` (${updates.commit.slice(0, 7)})` : "";
  const lastOk =
    typeof updates.lastSuccessfulCheckAt === "number"
      ? `Last successful check: ${relativeTime(updates.lastSuccessfulCheckAt)}`
      : "Last successful check: never";

  if (status === "update_available") {
    const latestVer = updates.latest?.version ?? "newer";
    return {
      status,
      pillText: `Update available: v${latestVer}`,
      pillClass: "ops-pill ops-pill--warn",
      summaryText: `Current: v${updates.currentVersion}${commitSuffix} | Latest: v${latestVer} | ${lastOk}`,
      errorText: null,
    };
  }
  if (status === "up_to_date") {
    return {
      status,
      pillText: `Up to date (v${updates.currentVersion})`,
      pillClass: "ops-pill ops-pill--ok",
      summaryText: `Current: v${updates.currentVersion}${commitSuffix} | Latest: v${updates.latest?.version ?? updates.currentVersion} | ${lastOk}`,
      errorText: null,
    };
  }
  if (status === "check_failed") {
    const reason = (updates.checkError ?? "").trim() || "Release server could not be reached";
    return {
      status,
      pillText: "Check failed",
      pillClass: "ops-pill ops-pill--warn",
      summaryText: `Current: v${updates.currentVersion}${commitSuffix} | ${lastOk}`,
      errorText: `Release check failed: ${reason}. ${lastOk}.`,
    };
  }
  return {
    status: "never_checked",
    pillText: "Not checked yet",
    pillClass: "ops-pill",
    summaryText: `Current: v${updates.currentVersion}${commitSuffix} | Release status has not been checked yet.`,
    errorText: null,
  };
}

interface OpsUsageSummary {
  todayTokens?: number;
  todayCostUsd?: number;
  dailyBudgetUsd?: number;
}

export const hubApp: AppDefinition = {
  id: "hub",
  name: "Hub",
  icon: "server",
  description: "Hub process health, SQLite status, LLM sidecar, and Hub software updates",
  singleton: true,
  mount(ctx: AppContext) {
    const root = h("div", { class: "ops-app ops-hub-app", dataset: { testid: "hub-view" } });
    const header = h(
      "div",
      { class: "ops-header" },
      h(
        "div",
        { class: "ops-header-title" },
        h("h2", {}, "Hub Control Plane"),
        h("span", { class: "ops-pill" }, "Scope: Hub"),
      ),
    );
    const body = h("div", { class: "ops-hub-body" });
    root.append(header, body);
    ctx.root.appendChild(root);

    let disposed = false;
    let checkingUpdates = false;
    let loading = false;

    async function load(checkUpdates = false): Promise<void> {
      if (disposed) return;
      if (!loading && body.children.length === 0) {
        body.replaceChildren(loadingBlock("Loading Hub health..."));
      }
      loading = true;
      try {
        const [health, updates, usage, fleet] = await Promise.all([
          ctx.api.get<HubHealthResponse>("/api/hub/health"),
          ctx.api
            .get<SystemUpdatesResponse>(
              checkUpdates ? "/api/system/updates?refresh=1" : "/api/system/updates",
            )
            .catch((err) => {
              if (checkUpdates) {
                ctx.toast.show(
                  err instanceof Error ? err.message : "Release check could not complete.",
                  { kind: "error" },
                );
              }
              return ctx.api.get<SystemUpdatesResponse>("/api/system/updates?check=0");
            }),
          ctx.api.get<OpsUsageSummary>("/api/ops/usage").catch(() => null),
          fetchFleetSummaries(ctx.api, false).catch(() => ({ items: [] as FleetNodeSummary[] })),
        ]);
        if (disposed) return;
        render(health, updates, usage, fleet.items ?? []);
      } catch (err) {
        if (disposed) return;
        body.replaceChildren(
          emptyBlock(
            "Failed to load Hub health",
            err instanceof Error ? err.message : String(err),
            h(
              "button",
              { type: "button", class: "btn btn-sm", onClick: () => void load(false) },
              "Retry",
            ),
          ),
        );
      } finally {
        loading = false;
      }
    }

    function render(
      health: HubHealthResponse,
      updates: SystemUpdatesResponse,
      usage: OpsUsageSummary | null,
      nodes: FleetNodeSummary[],
    ): void {
      const nodesOut = nodes.find((n) => n.isLocal);
      const upgradeCmd = [
        "curl -fsSLO https://github.com/willtanoe/astermon/releases/latest/download/install.sh",
        "curl -fsSLO https://github.com/willtanoe/astermon/releases/latest/download/SHA256SUMS",
        'grep " install.sh$" SHA256SUMS | sha256sum -c -',
        "sh install.sh --dry-run",
        "sudo sh install.sh",
        "sudo -u astermon-hub /usr/local/bin/astermon-hub doctor",
      ].join("\n");

      const children: HTMLElement[] = [];

      if (health.issues && health.issues.length > 0) {
        children.push(
          banner("warning", `Hub health degraded: ${health.issues.join("; ")}`),
        );
      }

      if (nodesOut) {
        children.push(
          h(
            "div",
            { class: "ops-card ops-hub-local-banner" },
            h(
              "div",
              { class: "ops-card-head" },
              h("strong", {}, `Co-located Local Node: ${nodesOut.label}`),
              h("span", { class: `ops-pill ops-pill--${nodesOut.status}` }, nodesOut.status),
              h(
                "button",
                {
                  type: "button",
                  class: "btn btn-sm btn-primary",
                  onClick: () => ctx.openApp("monitor", { nodeId: nodesOut.nodeId }),
                },
                "Open Local Node Monitor",
              ),
            ),
          ),
        );
      } else {
        children.push(
          emptyBlock(
            "Hub machine metrics unavailable: enroll the local node agent to monitor this host.",
            undefined,
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-primary",
                onClick: () => ctx.openApp("fleet"),
              },
              "Open Fleet",
            ),
          ),
        );
      }

      const kpiGrid = h(
        "div",
        { class: "mon-summary" },
        metricCard(
          "Hub Status",
          health.status.toUpperCase(),
          `Uptime ${formatDuration(health.uptimeSecs)}`,
        ),
        metricCard(
          "SQLite & WAL",
          health.dbOk ? "Healthy" : "Error",
          `DB ${formatBytes(health.dbSizeBytes)} / WAL ${formatBytes(health.walSizeBytes)}`,
        ),
        metricCard(
          "Metric Rollups",
          health.rollupsPaused ? "Paused (<500 MiB free)" : "Active",
          `${health.retentionDays}-day retention`,
        ),
        metricCard(
          "SSE Clients",
          String(health.sseClientCount),
          "Active browser event streams",
        ),
        metricCard(
          "LLM Sidecar",
          health.sidecar?.configured
            ? health.sidecar.reachable
              ? "Reachable"
              : "Unavailable"
            : "Not configured",
          health.sidecar?.lastError || health.sidecar?.model || "No model configured",
        ),
        metricCard(
          "Daily LLM Usage",
          usage?.todayCostUsd !== undefined ? `$${usage.todayCostUsd.toFixed(4)}` : "n/a",
          usage?.todayTokens !== undefined
            ? `${usage.todayTokens.toLocaleString()} tokens today`
            : "Usage unavailable",
        ),
      );
      children.push(kpiGrid);

      const checkBtn = h(
        "button",
        {
          type: "button",
          class: "btn btn-sm btn-primary",
          disabled: checkingUpdates,
          onClick: () => {
            checkingUpdates = true;
            void load(true).finally(() => {
              checkingUpdates = false;
            });
          },
        },
        checkingUpdates ? "Checking..." : "Check for Hub Updates",
      );
      const copyBtn = h(
        "button",
        {
          type: "button",
          class: "btn btn-sm",
          onClick: () => {
            void navigator.clipboard?.writeText(upgradeCmd);
            ctx.toast.show("Upgrade command copied to clipboard.", { kind: "success" });
          },
        },
        "Copy Upgrade Command",
      );

      const relState = describeHubReleaseState(updates);
      const updateCard = h(
        "section",
        { class: "ops-card ops-hub-updates" },
        h(
          "div",
          { class: "ops-card-head" },
          h("h3", {}, "Hub Software Release"),
          h("span", { class: relState.pillClass }, relState.pillText),
        ),
        h("p", { class: "ops-muted" }, relState.summaryText),
        relState.errorText ? banner("warning", relState.errorText) : null,
        h("pre", { class: "ops-pre" }, upgradeCmd),
        updates.upgradeDocs ? h("p", { class: "ops-muted" }, updates.upgradeDocs) : null,
        h("div", { class: "ops-card-actions" }, checkBtn, copyBtn),
      );
      children.push(updateCard);

      body.replaceChildren(...children.filter((x): x is HTMLElement => x !== null));
    }

    function metricCard(title: string, value: string, sub: string): HTMLElement {
      return h(
        "div",
        { class: "mon-card" },
        h("div", { class: "mon-card-title" }, title),
        h("div", { class: "mon-card-value" }, value),
        h("div", { class: "mon-card-sub muted small" }, sub),
      );
    }

    const offAttn = ctx.events.on("ops.attention", () => void load(false));
    const timer = window.setInterval(() => void load(false), 30_000);
    void load(false);

    return {
      destroy() {
        disposed = true;
        offAttn();
        window.clearInterval(timer);
      },
    };
  },
};
