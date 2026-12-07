// Control Panel → Components: component health, host resources, database and
// job counts. Realtime events refresh the affected numbers; there is no routine
// Refresh button or polling timer.

import { apiErrorMessage } from "../../core/api";
import { badge, card, statusBadge, usageBar } from "../../core/components";
import { debounceTask, getRealtime } from "../../core/realtime";
import { h } from "../../core/dom";
import {
  disableLocalNode,
  getLocalNodeStatus,
  setLocalNodeMutate,
  type LocalNodeStatus,
} from "../ops/api";
import { formatBytes, formatDateTime, formatDuration, formatTime } from "../../core/format";
import { iconSvg } from "../../core/icons";
import type { ComponentStatusResponse, SystemInfo, SystemSummary } from "../../core/types";
import { pageIntro, scrollToSection, type TabRenderContext } from "./common";

export async function renderComponentsTab(tab: TabRenderContext): Promise<(() => void) | void> {
  const { ctx, host, actions } = tab;
  host.replaceChildren();
  actions.replaceChildren();

  let lastUpdated: number | null = null;
  let loading = false;
  let disposed = false;

  const isAdmin = ctx.store.isAdmin();

  // The Control Panel header already names the page; no second heading.
  const intro = pageIntro(
    null,
    isAdmin
      ? "Live health of Astermon internals plus host resources and database footprint."
      : "Read-only health status of Astermon services and basic server information.",
  );

  const lastUpdatedLabel = h("span", { class: "small muted" });
  const toolbar = h(
    "div",
    { class: "cp-toolbar" },
    h("div", { class: "cp-toolbar-spacer" }),
    lastUpdatedLabel,
  );
  const content = h("div", { class: "components-content" });
  host.append(intro, toolbar, content);

  async function load(silent = false): Promise<void> {
    if (loading || disposed) return;
    loading = true;
    if (!silent) {
      content.replaceChildren(h("div", { class: "loading-block" }, h("span", { class: "spinner" }), h("span", { class: "muted" }, "Loading component health…")));
    }
    try {
      if (isAdmin) {
        const [components, info] = await Promise.all([
          ctx.api.get<ComponentStatusResponse>("/api/system/components"),
          ctx.api.get<SystemInfo>("/api/system/info"),
        ]);
        if (disposed) return;
        lastUpdated = Date.now();
        render(components, info);
      } else {
        const [components, summary] = await Promise.all([
          ctx.api.get<ComponentStatusResponse>("/api/system/components"),
          ctx.api.get<SystemSummary>("/api/system/summary"),
        ]);
        if (disposed) return;
        lastUpdated = Date.now();
        renderUser(components, summary);
      }
      lastUpdatedLabel.textContent = `Updated ${formatTime(lastUpdated)}`;
    } catch (error) {
      if (disposed) return;
      lastUpdatedLabel.textContent = "";
      content.replaceChildren(
        h(
          "div",
          { class: "error-state" },
          h("div", { class: "error-title" }, "Could not load component health"),
          h("div", { class: "error-detail" }, apiErrorMessage(error)),
          h("button", { class: "btn btn-sm", type: "button", onClick: () => void load() }, "Retry"),
        ),
      );
    } finally {
      loading = false;
    }
  }

  function render(components: ComponentStatusResponse, info: SystemInfo): void {
    content.replaceChildren();
    const grid = h("div", { class: "cp-grid" });

    // Health -------------------------------------------------------------
    const healthList = h("div", { class: "component-list" });
    const sorted = [...components.components].sort((a, b) => {
      const weight: Record<string, number> = { error: 0, warning: 1, ok: 2, disabled: 3 };
      return (weight[a.status] ?? 4) - (weight[b.status] ?? 4);
    });
    for (const component of sorted) {
      healthList.appendChild(
        h(
          "div",
          { class: `component-row component-${component.status}` },
          h("span", { class: "component-dot", ariaHidden: true }),
          h(
            "div",
            { class: "component-main" },
            h("div", { class: "component-name" }, component.name),
            h("div", { class: "component-detail small muted" }, component.detail || "—"),
          ),
          statusBadge(component.status),
        ),
      );
    }
    if (sorted.length === 0) {
      healthList.appendChild(h("div", { class: "table-empty" }, "No components reported."));
    }
    grid.appendChild(
      card({
        title: "Component health",
        subtitle: `${components.components.filter((component) => component.status === "ok").length} of ${components.components.length} healthy`,
        children: [healthList],
      }),
    );

    // Resources ----------------------------------------------------------
    const memoryTotal = info.host.memoryTotalBytes;
    const memoryUsed = Math.max(0, memoryTotal - info.host.memoryAvailableBytes);
    grid.appendChild(
      card({
        title: "Host resources",
        subtitle: `${info.host.hostname} · ${info.host.os}`,
        children: [
          info.host.memoryTotalBytes > 0
            ? h(
                "div",
                { class: "resource-row" },
                h(
                  "div",
                  { class: "resource-head" },
                  h("span", { class: "resource-label" }, iconSvg("memory", 15), "Memory"),
                  h("span", { class: "small muted" }, `${formatBytes(memoryUsed)} / ${formatBytes(memoryTotal)}`),
                ),
                usageBar(memoryUsed, memoryTotal),
              )
            : h("div", { class: "muted small" }, "Memory information unavailable."),
          h(
            "div",
            { class: "resource-row" },
            h(
              "div",
              { class: "resource-head" },
              h("span", { class: "resource-label" }, iconSvg("cpu", 15), "CPU"),
              h("span", { class: "small muted" }, `${info.host.cpuCount} core${info.host.cpuCount === 1 ? "" : "s"}`),
            ),
            h("div", { class: "small muted" }, `Uptime ${formatDuration(info.host.uptimeSecs)} · ${info.host.arch}`),
          ),
          diskRow("Data disk", info.dataDisk ?? info.storage),
        ],
      }),
    );

    // Database -----------------------------------------------------------
    grid.appendChild(
      card({
        title: "Database",
        subtitle: "SQLite footprint and record counts",
        children: [
          h(
            "div",
            { class: "stat-row" },
            statInline("Database size", formatBytes(info.database.totalBytes)),
            statInline("WAL", formatBytes(info.database.walBytes)),
            statInline("Users", String(info.counts.users)),
            statInline("Administrators", String(info.counts.admins)),
            statInline("Managed apps", String(info.counts.managedApps)),
            statInline("Jobs running", String(components.jobsRunning)),
          ),
          h(
            "div",
            { class: "small faint", style: "margin-top:10px" },
            `Host: ${info.host.kernel} · Astermon ${info.version} · server time ${formatTime(info.serverTime)}`,
          ),
        ],
      }),
    );

    // Local Node ("This server") -----------------------------------------
    const localHost = h("div", { class: "small muted" }, "Checking local node status…");
    void getLocalNodeStatus(ctx.api)
      .then((ln: LocalNodeStatus) => {
        localHost.replaceChildren();
        if (!ln.node) {
          localHost.append(
            h(
              "div",
              { class: "small muted" },
              "Local node is disabled or not enrolled. The Ops Agent has no view of this host until a local node is enrolled.",
            ),
          );
          return;
        }
        const toggle = h("input", { type: "checkbox", checked: ln.localMutateEnabled });
        toggle.addEventListener("change", () => {
          toggle.disabled = true;
          void setLocalNodeMutate(ctx.api, toggle.checked)
            .then(() => {
              ctx.toast.success(
                toggle.checked
                  ? "Local node mutations enabled (read-only off)"
                  : "Local node set to read-only",
              );
            })
            .catch((err) => {
              toggle.checked = !toggle.checked;
              ctx.toast.error(err instanceof Error ? err.message : "Failed to update local node policy");
            })
            .finally(() => {
              toggle.disabled = false;
            });
        });

        const disableBtn = h("button", { type: "button", class: "btn btn-danger btn-sm" }, "Disable local node");
        disableBtn.addEventListener("click", () => {
          if (!window.confirm("Disable the local node? The Ops Agent will have no view of this host.")) return;
          disableBtn.disabled = true;
          void disableLocalNode(ctx.api)
            .then(() => {
              ctx.toast.success("Local node disabled");
              refresh.run();
            })
            .catch((err) => {
              disableBtn.disabled = false;
              ctx.toast.error(err instanceof Error ? err.message : "Failed to disable local node");
            });
        });

        localHost.append(
          h("div", { class: "small" }, `${ln.node.label} (${ln.node.online ? "online" : "offline"})`),
          h(
            "label",
            { class: "row-gap small", style: "margin-top:8px;cursor:pointer" },
            toggle,
            "Allow mutating tools on this server (default: read-only)",
          ),
          h(
            "div",
            { class: "small muted", style: "margin-top:4px" },
            "Warning: enabling mutations allows approved Ops Agent actions to modify services or firewall rules on the hub host. Self-protection still blocks astermon-hub, astermon-node, and astermon-opencode-sidecar.",
          ),
          h("div", { style: "margin-top:8px" }, disableBtn),
          h("div", { class: "small muted", style: "margin-top:4px" }, "Note: if disabled or removed, the Ops Agent has no view of this host."),
        );
      })
      .catch(() => {
        localHost.textContent = "Local node status unavailable.";
      });

    grid.appendChild(
      card({
        title: "Local Node (This server)",
        subtitle: "First-class node agent inspecting the hub host",
        children: [localHost],
      }),
    );

    // Summary strip ------------------------------------------------------
    const failing = components.components.filter((component) => component.status === "error").length;
    const warnings = components.components.filter((component) => component.status === "warning").length;
    const summary = h(
      "div",
      { class: "cp-span-2 component-summary" },
      h("div", { class: `summary-pill${failing > 0 ? " is-error" : warnings > 0 ? " is-warn" : " is-ok"}` }, failing > 0 ? `${failing} component${failing === 1 ? "" : "s"} failing` : warnings > 0 ? `${warnings} warning${warnings === 1 ? "" : "s"}` : "All components healthy"),
      h("div", { class: "small muted" }, `Updated ${lastUpdated ? formatDateTime(lastUpdated) : "—"}`),
    );
    grid.appendChild(summary);
    content.appendChild(grid);
  }

  function renderUser(components: ComponentStatusResponse, summary: SystemSummary): void {
    content.replaceChildren();
    const grid = h("div", { class: "cp-grid" });

    const healthList = h("div", { class: "component-list" });
    const sorted = [...components.components].sort((a, b) => {
      const weight: Record<string, number> = { error: 0, warning: 1, ok: 2, disabled: 3 };
      return (weight[a.status] ?? 4) - (weight[b.status] ?? 4);
    });
    for (const component of sorted) {
      healthList.appendChild(
        h(
          "div",
          { class: `component-row component-${component.status}` },
          h("span", { class: "component-dot", ariaHidden: true }),
          h(
            "div",
            { class: "component-main" },
            h("div", { class: "component-name" }, component.name),
            h("div", { class: "component-detail small muted" }, component.detail || "—"),
          ),
          statusBadge(component.status),
        ),
      );
    }
    if (sorted.length === 0) {
      healthList.appendChild(h("div", { class: "table-empty" }, "No components reported."));
    }
    grid.appendChild(
      card({
        title: "Component health",
        subtitle: `${components.components.filter((component) => component.status === "ok").length} of ${components.components.length} healthy`,
        actions: badge("Read-only", "neutral"),
        children: [healthList],
      }),
    );

    grid.appendChild(
      card({
        title: "System info",
        subtitle: `${summary.product} ${summary.version}`,
        children: [
          h(
            "div",
            { class: "stat-row" },
            statInline("Operating system", summary.host.os || "Linux"),
            statInline("Architecture", summary.host.arch),
            statInline("CPU cores", String(summary.host.cpuCount)),
            statInline("Uptime", formatDuration(summary.host.uptimeSecs)),
            statInline("Your active jobs", String(components.jobsRunning)),
          ),
          h(
            "div",
            { class: "small faint", style: "margin-top:10px" },
            `Server time ${formatTime(summary.serverTime)}`,
          ),
        ],
      }),
    );

    const failing = components.components.filter((component) => component.status === "error").length;
    const warnings = components.components.filter((component) => component.status === "warning").length;

    // Version & Updates --------------------------------------------------
    const updateBody = h("div", { class: "small muted" }, "Checking release feed…");
    const checkUpdatesBtn = h(
      "button",
      {
        class: "btn btn-sm btn-secondary",
        type: "button",
        onClick: () => void loadUpdates(true),
      },
      "Check for updates",
    );
    async function loadUpdates(refresh: boolean): Promise<void> {
      try {
        const res = await ctx.api.get<{
          currentVersion: string;
          commit: string;
          updateAvailable: boolean;
          latest: { version: string; name: string; notes: string; url: string; publishedAt: string } | null;
          checkError: string | null;
          upgradeDocs: string;
        }>(`/api/system/updates${refresh ? "?refresh=1" : ""}`);
        const lines: HTMLElement[] = [
          h("div", {}, `Running v${res.currentVersion} (commit ${res.commit})`),
        ];
        if (res.latest) {
          lines.push(
            h(
              "div",
              { style: "margin-top:4px" },
              res.updateAvailable
                ? badge(`Update available: v${res.latest.version}`, "warn")
                : badge(`Up to date (latest v${res.latest.version})`, "ok"),
            ),
          );
          if (res.latest.notes) {
            lines.push(
              h("pre", { class: "ops-pre", style: "margin-top:8px;max-height:140px;overflow:auto" }, res.latest.notes),
            );
          }
        } else if (res.checkError) {
          lines.push(h("div", { class: "small muted", style: "margin-top:4px" }, `Release feed unavailable: ${res.checkError}`));
        }
        lines.push(h("div", { class: "small faint", style: "margin-top:8px" }, res.upgradeDocs));
        updateBody.replaceChildren(...lines);
      } catch (err) {
        updateBody.replaceChildren(h("div", { class: "small muted" }, apiErrorMessage(err)));
      }
    }
    grid.appendChild(
      card({
        title: "Version & updates",
        actions: checkUpdatesBtn,
        class: "cp-span-2",
        children: [updateBody],
      }),
    );
    void loadUpdates(false);

    grid.appendChild(
      h(
        "div",
        { class: "cp-span-2 component-summary" },
        h(
          "div",
          { class: `summary-pill${failing > 0 ? " is-error" : warnings > 0 ? " is-warn" : " is-ok"}` },
          failing > 0
            ? `${failing} component${failing === 1 ? "" : "s"} failing`
            : warnings > 0
              ? `${warnings} warning${warnings === 1 ? "" : "s"}`
              : "All components healthy",
        ),
        h("div", { class: "small muted" }, `Updated ${lastUpdated ? formatDateTime(lastUpdated) : "—"}`),
      ),
    );
    content.appendChild(grid);
  }

  function diskRow(label: string, disk: SystemInfo["dataDisk"] | null): HTMLElement | null {
    if (!disk || !disk.available) {
      return null;
    }
    return h(
      "div",
      { class: "resource-row" },
      h(
        "div",
        { class: "resource-head" },
        h("span", { class: "resource-label" }, iconSvg("disk", 15), label),
        h("span", { class: "small muted" }, `${formatBytes(disk.usedBytes)} / ${formatBytes(disk.totalBytes)}`),
      ),
      usageBar(disk.usedBytes ?? 0, disk.totalBytes ?? 0),
    );
  }

  function statInline(label: string, value: string): HTMLElement {
    return h(
      "div",
      { class: "stat-inline" },
      h("div", { class: "stat-label" }, label),
      h("div", { class: "stat-value-sm" }, value),
    );
  }

  await load();
  scrollToSection(host, tab.section);

  // Realtime: jobs, backups, apps, docker, settings and account changes all
  // affect something shown here. Progress events are ignored on purpose.
  const realtime = getRealtime(ctx.events);
  const refresh = debounceTask(() => void load(true), 600);
  const unsubscribers: Array<() => void> = [
    realtime.on("job.queued", () => refresh.run()),
    realtime.on("job.start", () => refresh.run()),
    realtime.on("job.done", () => refresh.run()),
    realtime.on("job.failed", () => refresh.run()),
    realtime.on("job.cancelled", () => refresh.run()),
    realtime.on("backup.changed", () => refresh.run()),
    realtime.on("app.changed", () => refresh.run()),
    realtime.on("docker.changed", () => refresh.run()),
    realtime.on("settings.changed", () => refresh.run()),
    realtime.on("user.changed", () => refresh.run()),
    realtime.onResync(() => refresh.run()),
  ];

  return () => {
    disposed = true;
    refresh.cancel();
    for (const unsubscribe of unsubscribers) unsubscribe();
  };
}
