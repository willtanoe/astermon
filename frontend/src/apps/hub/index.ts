// Hub Health & Updates screen (#/hub).
// Strictly Hub process and control-plane health only (no host OS/CPU/disk/mem metrics).

import { h } from "../../core/dom";
import { formatBytes, formatDuration, relativeTime } from "../../core/format";
import type { AppContext, AppDefinition } from "../../core/app";
import { fetchFleetSummaries, type FleetNodeSummary } from "../ops/api";
import {
  card,
  emptyState,
  noticeBanner,
  pageHeader,
  skeletonBlock,
  statusPill,
} from "../../ui/primitives";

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
    const header = pageHeader({
      title: "Hub Control Plane",
      badge: statusPill({ status: "neutral", label: "Hub Only" }),
      subtitle: "Control plane process health, database, LLM sidecar, and release status (not a managed node).",
    });
    const body = h("div", { class: "ops-hub-body" });
    root.append(header, body);
    ctx.root.appendChild(root);

    let disposed = false;
    let checkingUpdates = false;
    let loading = false;

    async function load(checkUpdates = false): Promise<void> {
      if (disposed) return;
      if (!loading && body.children.length === 0) {
        body.replaceChildren(skeletonBlock(5));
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
          emptyState({
            title: "Failed to load Hub health",
            detail: err instanceof Error ? err.message : String(err),
            action: h(
              "button",
              { type: "button", class: "btn btn-sm", onClick: () => void load(false) },
              "Retry",
            ),
          }),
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
          noticeBanner({
            kind: "warning",
            message: `Hub health degraded: ${health.issues.join("; ")}`,
          }),
        );
      }

      if (nodesOut) {
        children.push(
          card({
            title: `Co-located Local Node: ${nodesOut.label}`,
            badge: statusPill({
              status: nodesOut.status === "online" ? "online" : nodesOut.status === "stale" ? "stale" : "offline",
              label: nodesOut.status,
            }),
            actions: [
              h(
                "button",
                {
                  type: "button",
                  class: "btn btn-sm btn-primary",
                  onClick: () => ctx.openApp("monitor", { nodeId: nodesOut.nodeId }),
                },
                "Open Local Node Monitor",
              ),
            ],
            body: [
              h(
                "p",
                { class: "ops-muted" },
                "Host OS metrics (CPU, memory, disk, services) belong to the co-located node agent, not the Hub process.",
              ),
            ],
          }),
        );
      } else {
        children.push(
          emptyState({
            title: "Hub machine metrics unavailable: enroll the local node agent to monitor this host.",
            action: h(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-primary",
                onClick: () => ctx.openApp("fleet"),
              },
              "Open Fleet",
            ),
          }),
        );
      }

      const tlsHttps = window.location.protocol === "https:";
      const kpiGrid = h(
        "div",
        { class: "ui-card-grid" },
        card({
          title: "Hub Process",
          badge: statusPill({
            status: health.status === "ok" ? "ok" : "warning",
            label: health.status.toUpperCase(),
          }),
          body: [
            h("div", { class: "ui-stat-value" }, `v${health.version}`),
            h("div", { class: "ui-stat-detail" }, `Uptime ${formatDuration(health.uptimeSecs)}`),
          ],
        }),
        card({
          title: "Database & Rollups",
          badge: statusPill({ status: health.dbOk ? "ok" : "critical", label: health.dbOk ? "Healthy" : "Error" }),
          body: [
            h("div", { class: "ui-stat-value" }, formatBytes(health.dbSizeBytes)),
            h(
              "div",
              { class: "ui-stat-detail" },
              `WAL ${formatBytes(health.walSizeBytes)} | Rollups ${health.rollupsPaused ? "paused" : "active"} (${health.retentionDays}d)`,
            ),
          ],
        }),
        card({
          title: "Ops Agent LLM",
          badge: statusPill({
            status: health.sidecar?.configured ? (health.sidecar.reachable ? "ok" : "warning") : "neutral",
            label: health.sidecar?.configured ? (health.sidecar.reachable ? "Reachable" : "Unavailable") : "Not configured",
          }),
          actions: [
            h("a", { class: "btn btn-sm", href: "#/settings/settings" }, "Configure"),
          ],
          body: [
            h(
              "div",
              { class: "ui-stat-value" },
              health.sidecar?.configured ? health.sidecar.model || "Configured" : "Not configured",
            ),
            h(
              "div",
              { class: "ui-stat-detail" },
              health.sidecar?.configured
                ? `Today: ${usage?.todayCostUsd !== undefined ? `$${usage.todayCostUsd.toFixed(4)}` : "n/a"}`
                : "Set a model in Settings to enable the Ops Agent.",
            ),
          ],
        }),
        card({
          title: "Live updates",
          badge: statusPill({ status: health.sseClientCount > 0 ? "ok" : "neutral", label: `${health.sseClientCount} connected` }),
          body: [
            h("div", { class: "ui-stat-value" }, `${health.sseClientCount}`),
            h("div", { class: "ui-stat-detail" }, "Open server-sent event streams."),
          ],
        }),
        card({
          title: "Origin & TLS",
          badge: statusPill({
            status: tlsHttps ? "ok" : "warning",
            label: tlsHttps ? "HTTPS" : "HTTP",
          }),
          body: [
            h("div", { class: "ui-stat-value" }, window.location.host),
            h(
              "div",
              { class: "ui-stat-detail" },
              tlsHttps
                ? "Browser connection is encrypted over HTTPS."
                : "Plain HTTP connection; terminate TLS via reverse proxy for production.",
            ),
          ],
        }),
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
      const updateCard = card({
        title: "Hub Software Release",
        badge: statusPill({
          status:
            relState.status === "up_to_date"
              ? "ok"
              : relState.status === "never_checked"
                ? "neutral"
                : "warning",
          label: relState.pillText,
        }),
        actions: [checkBtn, copyBtn],
        body: [
          h("p", { class: "ops-muted" }, relState.summaryText),
          relState.errorText ? noticeBanner({ kind: "warning", message: relState.errorText }) : null,
          h("pre", { class: "ops-pre" }, upgradeCmd),
          updates.upgradeDocs ? h("p", { class: "ops-muted" }, updates.upgradeDocs) : null,
        ],
      });
      children.push(updateCard);

      body.replaceChildren(...children.filter((x): x is HTMLElement => x !== null));
    }

    const offAttn = ctx.events.on("ops.attention", () => void load(false));
    void load(false);

    return {
      destroy() {
        disposed = true;
        offAttn();
      },
    };
  },
};
