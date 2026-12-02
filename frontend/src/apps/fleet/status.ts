// Fleet Node Status Panel and pure grouping/sorting/graceful-absence helpers.

import { h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import type { NodeServiceItem, NodeStatusReport } from "../ops/api";

const STATE_WEIGHT: Record<string, number> = {
  failed: 0,
  activating: 1,
  deactivating: 2,
  reloading: 3,
  active: 4,
  inactive: 5,
};

/** Sort services with failed first, then active, then inactive, then alphabetically by name. */
export function sortServicesForDisplay(services: NodeServiceItem[]): NodeServiceItem[] {
  return [...services].sort((a, b) => {
    const wa = STATE_WEIGHT[a.active] ?? 6;
    const wb = STATE_WEIGHT[b.active] ?? 6;
    if (wa !== wb) return wa - wb;
    return a.name.localeCompare(b.name);
  });
}

/** Group services into failed / active / inactive buckets. */
export function groupServicesByState(services: NodeServiceItem[]): {
  failed: NodeServiceItem[];
  active: NodeServiceItem[];
  other: NodeServiceItem[];
} {
  const sorted = sortServicesForDisplay(services);
  const failed: NodeServiceItem[] = [];
  const active: NodeServiceItem[] = [];
  const other: NodeServiceItem[] = [];
  for (const s of sorted) {
    if (s.active === "failed") failed.push(s);
    else if (s.active === "active") active.push(s);
    else other.push(s);
  }
  return { failed, active, other };
}

export function formatOptionalMetric(
  value: number | null | undefined,
  suffix = "",
  digits = 1,
): string {
  if (value === null || value === undefined || Number.isNaN(value)) return "—";
  return `${digits === 0 ? Math.round(value) : value.toFixed(digits)}${suffix}`;
}

function formatUptime(secs?: number): string {
  if (typeof secs !== "number" || !Number.isFinite(secs)) return "—";
  const d = Math.floor(secs / 86400);
  const hPart = Math.floor((secs % 86400) / 3600);
  const mPart = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${hPart}h`;
  if (hPart > 0) return `${hPart}h ${mPart}m`;
  return `${mPart}m`;
}

export function renderNodeStatusPanel(
  report: NodeStatusReport,
  onRefresh: () => void,
): HTMLElement {
  const panel = h("section", { class: "ops-node-status-panel" });
  const header = h(
    "div",
    { class: "ops-run-header" },
    h(
      "div",
      {},
      h("strong", {}, `${report.label} `),
      h("span", { class: `ops-badge ${report.online ? "ops-badge-ok" : "ops-badge-error"}` }, report.online ? "online" : "offline"),
      h("span", { class: "ops-meta" }, ` · ${report.nodeId} · agent ${report.agentVersion || "—"}`),
    ),
    h(
      "div",
      { class: "row-gap" },
      h("span", { class: "ops-meta" }, `Cached ${formatDateTime(report.cachedAt)}`),
      h("button", { class: "btn btn-sm", type: "button", onClick: onRefresh }, "Refresh Status"),
    ),
  );
  panel.append(header);

  if (!report.online) {
    panel.append(
      h(
        "div",
        { class: "ops-banner ops-banner--warn" },
        "Node is currently offline; live telemetry is unavailable until it reconnects.",
      ),
    );
    return panel;
  }

  // Host Overview
  const ov = report.overview;
  if (ov) {
    const memGb =
      typeof ov.memTotalKb === "number" && typeof ov.memAvailableKb === "number"
        ? `${((ov.memTotalKb - ov.memAvailableKb) / 1048576).toFixed(1)} / ${(ov.memTotalKb / 1048576).toFixed(1)} GiB (${formatOptionalMetric(ov.memUsedPercent, "%")})`
        : formatOptionalMetric(ov.memUsedPercent, "%");
    panel.append(
      h(
        "div",
        { class: "ops-cards" },
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Host & OS"), h("div", {}, ov.hostname ?? "—"), h("div", { class: "ops-meta" }, `${ov.os ?? "Linux"} · ${ov.kernel ?? ""}`)),
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Uptime & Cores"), h("div", {}, formatUptime(ov.uptimeSecs)), h("div", { class: "ops-meta" }, `${ov.cores ?? "—"} CPU cores`)),
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Load (1m / 5m / 15m)"), h("div", {}, `${formatOptionalMetric(ov.load1, "", 2)} / ${formatOptionalMetric(ov.load5, "", 2)} / ${formatOptionalMetric(ov.load15, "", 2)}`)),
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Memory"), h("div", {}, memGb)),
      ),
    );
  }

  // Disk filesystems (graceful absence if omitted/empty)
  const filesystems = report.disk?.filesystems ?? [];
  if (filesystems.length > 0) {
    const rows = filesystems.map((fs) =>
      h("tr", {}, h("td", {}, fs.mount), h("td", {}, `${fs.usedPercent}%`)),
    );
    panel.append(
      h("h4", { class: "ops-section-title" }, "Filesystems"),
      h(
        "table",
        { class: "ops-table" },
        h("thead", {}, h("tr", {}, h("th", {}, "Mount"), h("th", {}, "Used"))),
        h("tbody", {}, ...rows),
      ),
    );
  }

  // Services (grouped/sorted with failed first; hidden/absent if unavailable)
  const svcItems = report.services?.services;
  if (svcItems && svcItems.length > 0) {
    const sorted = sortServicesForDisplay(svcItems);
    const filterInput = h("input", {
      class: "ops-input",
      type: "search",
      placeholder: "Filter services…",
      style: "max-width:220px",
    }) as HTMLInputElement;
    const tbody = h("tbody", {});
    const renderSvcRows = (q: string) => {
      const needle = q.trim().toLowerCase();
      const filtered = needle
        ? sorted.filter((s) => s.name.toLowerCase().includes(needle) || s.active.toLowerCase().includes(needle))
        : sorted;
      tbody.replaceChildren(
        ...filtered.slice(0, 60).map((s) =>
          h(
            "tr",
            {},
            h("td", {}, s.name),
            h(
              "td",
              {},
              h(
                "span",
                { class: `ops-badge ${s.active === "failed" ? "ops-badge-error" : s.active === "active" ? "ops-badge-ok" : ""}` },
                `${s.active}/${s.sub}`,
              ),
            ),
            h("td", { class: "ops-meta" }, s.description),
          ),
        ),
      );
    };
    filterInput.addEventListener("input", () => renderSvcRows(filterInput.value));
    renderSvcRows("");
    panel.append(
      h(
        "div",
        { class: "ops-run-header", style: "margin-top:12px" },
        h("h4", { class: "ops-section-title" }, `Services (${report.services?.active ?? 0} active, ${report.services?.failed ?? 0} failed)`),
        filterInput,
      ),
      h(
        "table",
        { class: "ops-table" },
        h("thead", {}, h("tr", {}, h("th", {}, "Unit"), h("th", {}, "State"), h("th", {}, "Description"))),
        tbody,
      ),
    );
  }

  // Top Processes
  const procs = report.processes?.processes ?? [];
  if (procs.length > 0) {
    panel.append(
      h("h4", { class: "ops-section-title" }, "Top Processes"),
      h(
        "table",
        { class: "ops-table" },
        h("thead", {}, h("tr", {}, h("th", {}, "PID"), h("th", {}, "User"), h("th", {}, "Command"), h("th", {}, "CPU%"), h("th", {}, "MEM%"))),
        h(
          "tbody",
          {},
          ...procs.map((p) =>
            h(
              "tr",
              {},
              h("td", {}, String(p.pid)),
              h("td", {}, p.user),
              h("td", {}, p.comm),
              h("td", {}, `${p.cpuPercent.toFixed(1)}%`),
              h("td", {}, `${p.memPercent.toFixed(1)}%`),
            ),
          ),
        ),
      ),
    );
  }

  // Listening Ports
  const ports = report.ports?.ports ?? [];
  if (ports.length > 0) {
    panel.append(
      h("h4", { class: "ops-section-title" }, "Listening Ports"),
      h(
        "table",
        { class: "ops-table" },
        h("thead", {}, h("tr", {}, h("th", {}, "Proto"), h("th", {}, "Local Address"), h("th", {}, "Process"))),
        h(
          "tbody",
          {},
          ...ports.slice(0, 30).map((p) =>
            h("tr", {}, h("td", {}, p.proto), h("td", {}, p.localAddr), h("td", { class: "ops-meta" }, p.process || "—")),
          ),
        ),
      ),
    );
  }

  // Optional PM2: only render processes when available === true (graceful absence otherwise)
  if (report.pm2?.available && (report.pm2.processes?.length ?? 0) > 0) {
    panel.append(
      h("h4", { class: "ops-section-title" }, "PM2 Processes"),
      h(
        "table",
        { class: "ops-table" },
        h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", {}, "PID"), h("th", {}, "Status"), h("th", {}, "Restarts"))),
        h(
          "tbody",
          {},
          ...report.pm2.processes!.map((p) =>
            h("tr", {}, h("td", {}, p.name), h("td", {}, String(p.pid)), h("td", {}, p.status), h("td", {}, String(p.restarts))),
          ),
        ),
      ),
    );
  }

  return panel;
}
