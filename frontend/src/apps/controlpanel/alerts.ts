// Control Panel → Alerts: global and per-node threshold settings and alert history.

import { apiErrorMessage } from "../../core/api";
import { card } from "../../core/components";
import { h } from "../../core/dom";
import { formField, withButtonBusy } from "../../core/forms";
import type { OpsNode } from "../ops/api";
import { pageIntro, type TabRenderContext } from "./common";

interface AlertThresholds {
  diskPercent: number;
  memoryPercent: number;
  failedUnits: number;
  loadPerCore: number;
  offlineSecs: number;
  recoveryMargin: number;
  cooldownSecs: number;
  bucketStep: number;
  pollSecs: number;
}

interface NodeOverride {
  diskPercent?: number | null;
  memoryPercent?: number | null;
  failedUnits?: number | null;
  loadPerCore?: number | null;
  offlineSecs?: number | null;
}

interface AlertConfig {
  global: AlertThresholds;
  nodes: Record<string, NodeOverride>;
}

interface AlertRecord {
  id: string;
  nodeId: string;
  nodeLabel: string | null;
  kind: string;
  severity: string;
  bucket: number;
  value: number;
  threshold: number;
  message: string;
  status: string;
  createdAt: number;
  updatedAt: number;
  resolvedAt: number | null;
  ackedBy: number | null;
  ackedAt: number | null;
}

function numInput(value: number | null | undefined, step = "1", placeholder = ""): HTMLInputElement {
  return h("input", {
    class: "input",
    type: "number",
    step,
    min: "0",
    value: value === null || value === undefined ? "" : String(value),
    placeholder,
  });
}

function optionalNum(input: HTMLInputElement): number | null {
  const raw = input.value.trim();
  if (!raw) return null;
  const n = Number(raw);
  return Number.isFinite(n) ? n : null;
}

function formatTime(ms: number): string {
  try {
    return new Date(ms).toLocaleString();
  } catch {
    return String(ms);
  }
}

export async function renderAlertsTab(tab: TabRenderContext): Promise<() => void> {
  const { ctx, host, actions } = tab;
  host.replaceChildren();
  actions.replaceChildren();

  const [cfgRes, nodesRes] = await Promise.all([
    ctx.api.get<{ config: AlertConfig }>("/api/ops/alerts/config"),
    ctx.api.get<{ nodes: OpsNode[] }>("/api/ops/nodes").catch(() => ({ nodes: [] as OpsNode[] })),
  ]);

  let config = cfgRes.config;
  const nodes = nodesRes.nodes ?? [];
  let statusFilter = "";

  const intro = pageIntro(
    "Proactive Alerts",
    "Configure threshold alerts for fleet nodes, per-node overrides, and acknowledge active or past alerts.",
  );

  // ---------------------------------------------------------------- Global thresholds
  const gDisk = numInput(config.global.diskPercent, "1");
  const gMem = numInput(config.global.memoryPercent, "1");
  const gFailed = numInput(config.global.failedUnits, "1");
  const gLoad = numInput(config.global.loadPerCore, "0.1");
  const gOffline = numInput(config.global.offlineSecs, "10");
  const gMargin = numInput(config.global.recoveryMargin, "1");
  const gCooldown = numInput(config.global.cooldownSecs, "60");
  const gPoll = numInput(config.global.pollSecs, "5");

  const saveGlobalBtn = h("button", { class: "btn btn-primary", type: "submit" }, "Save thresholds");
  const globalForm = h(
    "form",
    {
      class: "cp-form",
      onSubmit: async (ev: Event) => {
        ev.preventDefault();
        const next: AlertConfig = {
          global: {
            diskPercent: Number(gDisk.value),
            memoryPercent: Number(gMem.value),
            failedUnits: Number(gFailed.value),
            loadPerCore: Number(gLoad.value),
            offlineSecs: Number(gOffline.value),
            recoveryMargin: Number(gMargin.value),
            cooldownSecs: Number(gCooldown.value),
            bucketStep: config.global.bucketStep ?? 5,
            pollSecs: Number(gPoll.value),
          },
          nodes: config.nodes ?? {},
        };
        await withButtonBusy(saveGlobalBtn, "Saving…", async () => {
          try {
            const res = await ctx.api.put<{ config: AlertConfig }>("/api/ops/alerts/config", next);
            config = res.config;
            ctx.toast.show("Alert thresholds saved", { kind: "success" });
          } catch (err) {
            ctx.toast.show(apiErrorMessage(err), { kind: "error" });
          }
        });
      },
    },
    h(
      "div",
      { class: "cp-grid-2" },
      formField({ label: "Disk usage (%)", control: gDisk, hint: "Default 85%" }).el,
      formField({ label: "Memory usage (%)", control: gMem, hint: "Default 90%" }).el,
      formField({ label: "Failed systemd units", control: gFailed, hint: "Default 1" }).el,
      formField({ label: "Load per core", control: gLoad, hint: "Default 2.0" }).el,
      formField({ label: "Offline threshold (seconds)", control: gOffline, hint: "Default 180s" }).el,
      formField({ label: "Recovery margin", control: gMargin, hint: "Hysteresis below threshold before resolving" }).el,
      formField({ label: "Re-notify cooldown (seconds)", control: gCooldown, hint: "Default 3600s" }).el,
      formField({ label: "Poll interval (seconds)", control: gPoll, hint: "Background poll cadence (15–3600s)" }).el,
    ),
    h("div", { class: "cp-form-actions" }, saveGlobalBtn),
  );

  // ---------------------------------------------------------------- Per-node overrides
  const nodeSelect = h("select", { class: "input" }) as HTMLSelectElement;
  for (const n of nodes) {
    nodeSelect.append(h("option", { value: n.id }, `${n.label} (${n.id})`));
  }
  const oDisk = numInput(null, "1", "Inherit global");
  const oMem = numInput(null, "1", "Inherit global");
  const oFailed = numInput(null, "1", "Inherit global");
  const oLoad = numInput(null, "0.1", "Inherit global");
  const oOffline = numInput(null, "10", "Inherit global");

  function loadNodeOverride(): void {
    const ov = (config.nodes ?? {})[nodeSelect.value] ?? {};
    oDisk.value = ov.diskPercent != null ? String(ov.diskPercent) : "";
    oMem.value = ov.memoryPercent != null ? String(ov.memoryPercent) : "";
    oFailed.value = ov.failedUnits != null ? String(ov.failedUnits) : "";
    oLoad.value = ov.loadPerCore != null ? String(ov.loadPerCore) : "";
    oOffline.value = ov.offlineSecs != null ? String(ov.offlineSecs) : "";
  }
  nodeSelect.addEventListener("change", loadNodeOverride);
  if (nodes.length > 0) loadNodeOverride();

  const saveOverrideBtn = h("button", { class: "btn btn-secondary", type: "button" }, "Save node override");
  const clearOverrideBtn = h("button", { class: "btn btn-ghost", type: "button" }, "Clear override");

  saveOverrideBtn.addEventListener("click", async () => {
    if (!nodeSelect.value) return;
    const ov: NodeOverride = {
      diskPercent: optionalNum(oDisk),
      memoryPercent: optionalNum(oMem),
      failedUnits: optionalNum(oFailed),
      loadPerCore: optionalNum(oLoad),
      offlineSecs: optionalNum(oOffline),
    };
    const nextNodes = { ...(config.nodes ?? {}), [nodeSelect.value]: ov };
    await withButtonBusy(saveOverrideBtn, "Saving…", async () => {
      try {
        const res = await ctx.api.put<{ config: AlertConfig }>("/api/ops/alerts/config", {
          ...config,
          nodes: nextNodes,
        });
        config = res.config;
        ctx.toast.show("Node override saved", { kind: "success" });
      } catch (err) {
        ctx.toast.show(apiErrorMessage(err), { kind: "error" });
      }
    });
  });

  clearOverrideBtn.addEventListener("click", async () => {
    if (!nodeSelect.value) return;
    const nextNodes = { ...(config.nodes ?? {}) };
    delete nextNodes[nodeSelect.value];
    await withButtonBusy(clearOverrideBtn, "Clearing…", async () => {
      try {
        const res = await ctx.api.put<{ config: AlertConfig }>("/api/ops/alerts/config", {
          ...config,
          nodes: nextNodes,
        });
        config = res.config;
        loadNodeOverride();
        ctx.toast.show("Node override cleared", { kind: "success" });
      } catch (err) {
        ctx.toast.show(apiErrorMessage(err), { kind: "error" });
      }
    });
  });

  const overrideBody =
    nodes.length === 0
      ? h("p", { class: "muted" }, "No enrolled nodes yet.")
      : h(
          "div",
          { class: "cp-form" },
          formField({ label: "Node", control: nodeSelect }).el,
          h(
            "div",
            { class: "cp-grid-2" },
            formField({ label: "Disk (%)", control: oDisk }).el,
            formField({ label: "Memory (%)", control: oMem }).el,
            formField({ label: "Failed units", control: oFailed }).el,
            formField({ label: "Load / core", control: oLoad }).el,
            formField({ label: "Offline (s)", control: oOffline }).el,
          ),
          h("div", { class: "cp-form-actions" }, saveOverrideBtn, clearOverrideBtn),
        );

  // ---------------------------------------------------------------- Alert history
  const filterSelect = h(
    "select",
    { class: "input", style: "max-width: 160px" },
    h("option", { value: "" }, "All statuses"),
    h("option", { value: "open" }, "Open only"),
    h("option", { value: "resolved" }, "Resolved only"),
  ) as HTMLSelectElement;
  const refreshBtn = h("button", { class: "btn btn-secondary", type: "button" }, "Refresh");
  const historyHost = h("div", { class: "cp-alerts-history" });

  async function loadHistory(): Promise<void> {
    const qs = statusFilter ? `?status=${encodeURIComponent(statusFilter)}` : "";
    try {
      const res = await ctx.api.get<{ alerts: AlertRecord[] }>(`/api/ops/alerts${qs}`);
      const items = res.alerts ?? [];
      if (items.length === 0) {
        historyHost.replaceChildren(h("p", { class: "muted" }, "No alerts recorded."));
        return;
      }
      const rows = items.map((a) => {
        const ackBtn =
          a.ackedAt !== null
            ? h("span", { class: "muted" }, "Acked")
            : h(
                "button",
                {
                  class: "btn btn-sm btn-secondary",
                  type: "button",
                  onClick: async () => {
                    await withButtonBusy(ackBtn as HTMLButtonElement, "Acking…", async () => {
                      await ctx.api.post(`/api/ops/alerts/${encodeURIComponent(a.id)}/ack`, {});
                      await loadHistory();
                    });
                  },
                },
                "Acknowledge",
              );
        return h(
          "tr",
          {},
          h("td", {}, formatTime(a.createdAt)),
          h("td", {}, a.nodeLabel || a.nodeId),
          h("td", {}, a.kind),
          h("td", {}, h("span", { class: `ops-badge ops-badge-${a.severity}` }, a.severity)),
          h("td", {}, a.message),
          h("td", {}, a.status),
          h("td", {}, ackBtn),
        );
      });
      historyHost.replaceChildren(
        h(
          "div",
          { class: "table-scroll" },
          h(
            "table",
            { class: "data-table" },
            h(
              "thead",
              {},
              h(
                "tr",
                {},
                h("th", {}, "Time"),
                h("th", {}, "Node"),
                h("th", {}, "Metric"),
                h("th", {}, "Severity"),
                h("th", {}, "Details"),
                h("th", {}, "Status"),
                h("th", {}, "Action"),
              ),
            ),
            h("tbody", {}, ...rows),
          ),
        ),
      );
    } catch (err) {
      historyHost.replaceChildren(h("p", { class: "error-text" }, apiErrorMessage(err)));
    }
  }

  filterSelect.addEventListener("change", () => {
    statusFilter = filterSelect.value;
    void loadHistory();
  });
  refreshBtn.addEventListener("click", () => void loadHistory());
  const unsub = ctx.events.on("ops.alert", () => {
    void loadHistory();
  });

  host.append(
    intro,
    card({ title: "Global thresholds", children: [globalForm] }),
    card({ title: "Per-node overrides", children: [overrideBody] }),
    card({
      title: "Alert history",
      actions: h("div", { class: "row-gap" }, filterSelect, refreshBtn),
      children: [historyHost],
    }),
  );

  await loadHistory();
  return () => {
    unsub();
  };
}
