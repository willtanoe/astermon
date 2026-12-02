// Fleet Node Status Panel: category grouping, sort toggle, and graceful absence (no placeholders).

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

const CATEGORY_ORDER = [
  "App & Web",
  "Database & Cache",
  "Container & VM",
  "Network & Security",
  "Monitoring & Log",
  "System & Core",
];

export type ServiceSortMode = "category" | "name";

export function classifyServiceCategory(s: NodeServiceItem): string {
  if (s.category && CATEGORY_ORDER.includes(s.category)) return s.category;
  const lower = s.name.toLowerCase();
  if (/(postgres|mysql|mariadb|redis|valkey|mongo|memcached|clickhouse|sqlite|influx)/.test(lower)) {
    return "Database & Cache";
  }
  if (/(docker|containerd|podman|libvirt|qemu|virt|lxc|crio|kubelet)/.test(lower)) {
    return "Container & VM";
  }
  if (/(prometheus|grafana|alertmanager|node_exporter|journald|rsyslog|syslog|fluent|vector|loki|promtail|telegraf|zabbix|netdata|auditd|sysstat)/.test(lower)) {
    return "Monitoring & Log";
  }
  if (/(firewall|fail2ban|nftables|iptables|ufw|sshd|ssh\.|wireguard|openvpn|tailscale|networkmanager|systemd-resolved|systemd-networkd|unbound|named|dnsmasq|chrony|ntpd)/.test(lower)) {
    return "Network & Security";
  }
  if (/(astermon|opencode|nginx|caddy|haproxy|traefik|httpd|apache|pm2|gunicorn|uvicorn|puma|tomcat|node|php|ruby|java|dotnet)/.test(lower)) {
    return "App & Web";
  }
  if (s.fragmentPath && s.fragmentPath.startsWith("/etc/systemd/system/")) {
    return "App & Web";
  }
  return "System & Core";
}

/** Sort services within category (failed first, then active, then inactive, then name) or globally by name. */
export function sortServicesForDisplay(
  services: NodeServiceItem[],
  mode: ServiceSortMode = "category",
): NodeServiceItem[] {
  return [...services].sort((a, b) => {
    if (mode === "name") {
      return a.name.localeCompare(b.name);
    }
    const ca = CATEGORY_ORDER.indexOf(classifyServiceCategory(a));
    const cb = CATEGORY_ORDER.indexOf(classifyServiceCategory(b));
    if (ca !== cb) return (ca === -1 ? 99 : ca) - (cb === -1 ? 99 : cb);
    const wa = STATE_WEIGHT[a.active] ?? 6;
    const wb = STATE_WEIGHT[b.active] ?? 6;
    if (wa !== wb) return wa - wb;
    return a.name.localeCompare(b.name);
  });
}

/** Group services by category (failed stays in its normal category AND is returned in `failed`). */
export function groupServicesByCategory(
  services: NodeServiceItem[],
  mode: ServiceSortMode = "category",
): {
  failed: NodeServiceItem[];
  groups: Array<{ category: string; items: NodeServiceItem[] }>;
} {
  const sorted = sortServicesForDisplay(services, mode);
  const failed = sorted.filter((s) => s.active === "failed");
  if (mode === "name") {
    return { failed, groups: [{ category: "All Services (A–Z)", items: sorted }] };
  }
  const buckets = new Map<string, NodeServiceItem[]>();
  for (const s of sorted) {
    const cat = classifyServiceCategory(s);
    const arr = buckets.get(cat) ?? [];
    arr.push(s);
    buckets.set(cat, arr);
  }
  const groups = Array.from(buckets.entries()).map(([category, items]) => ({ category, items }));
  return { failed, groups };
}

export function formatOptionalMetric(
  value: number | null | undefined,
  suffix = "",
  digits = 1,
): string {
  if (value === null || value === undefined || Number.isNaN(value)) return "";
  return `${digits === 0 ? Math.round(value) : value.toFixed(digits)}${suffix}`;
}

function formatUptime(secs?: number): string | null {
  if (typeof secs !== "number" || !Number.isFinite(secs)) return null;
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
  const metaParts = [report.nodeId];
  if (report.agentVersion) metaParts.push(`agent ${report.agentVersion}`);
  const header = h(
    "div",
    { class: "ops-run-header" },
    h(
      "div",
      {},
      h("strong", {}, `${report.label} `),
      h(
        "span",
        { class: `ops-badge ${report.online ? "ops-badge-ok" : "ops-badge-error"}` },
        report.online ? "online" : "offline",
      ),
      h("span", { class: "ops-meta" }, ` · ${metaParts.join(" · ")}`),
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
      h("div", { class: "ops-banner ops-banner--warn" }, "Node is offline."),
    );
    return panel;
  }

  // Host Overview cards — only render cards that have actual data (no placeholders).
  const ov = report.overview;
  if (ov) {
    const cards: HTMLElement[] = [];
    if (ov.hostname || ov.os || ov.kernel) {
      const sub = [ov.os, ov.kernel].filter(Boolean).join(" · ");
      cards.push(
        h(
          "div",
          { class: "ops-card" },
          h("div", { class: "ops-meta" }, "Host & OS"),
          ...(ov.hostname ? [h("div", {}, ov.hostname)] : []),
          ...(sub ? [h("div", { class: "ops-meta" }, sub)] : []),
        ),
      );
    }
    const up = formatUptime(ov.uptimeSecs);
    if (up || typeof ov.cores === "number") {
      cards.push(
        h(
          "div",
          { class: "ops-card" },
          h("div", { class: "ops-meta" }, "Uptime & Cores"),
          ...(up ? [h("div", {}, up)] : []),
          ...(typeof ov.cores === "number" ? [h("div", { class: "ops-meta" }, `${ov.cores} CPU cores`)] : []),
        ),
      );
    }
    const loads = [ov.load1, ov.load5, ov.load15]
      .filter((x): x is number => typeof x === "number" && Number.isFinite(x))
      .map((x) => x.toFixed(2));
    if (loads.length > 0) {
      cards.push(
        h(
          "div",
          { class: "ops-card" },
          h("div", { class: "ops-meta" }, "Load (1m / 5m / 15m)"),
          h("div", {}, loads.join(" / ")),
        ),
      );
    }
    if (typeof ov.memTotalKb === "number" && typeof ov.memAvailableKb === "number") {
      const usedGiB = ((ov.memTotalKb - ov.memAvailableKb) / 1048576).toFixed(1);
      const totalGiB = (ov.memTotalKb / 1048576).toFixed(1);
      const pct = typeof ov.memUsedPercent === "number" ? ` (${ov.memUsedPercent.toFixed(1)}%)` : "";
      cards.push(
        h(
          "div",
          { class: "ops-card" },
          h("div", { class: "ops-meta" }, "Memory"),
          h("div", {}, `${usedGiB} / ${totalGiB} GiB${pct}`),
        ),
      );
    } else if (typeof ov.memUsedPercent === "number") {
      cards.push(
        h(
          "div",
          { class: "ops-card" },
          h("div", { class: "ops-meta" }, "Memory"),
          h("div", {}, `${ov.memUsedPercent.toFixed(1)}%`),
        ),
      );
    }
    if (cards.length > 0) {
      panel.append(h("div", { class: "ops-cards" }, ...cards));
    }
  }

  // Disk filesystems (graceful absence when omitted/empty)
  const filesystems = report.disk?.filesystems ?? [];
  if (filesystems.length > 0) {
    panel.append(
      h("h4", { class: "ops-section-title" }, "Filesystems"),
      h(
        "table",
        { class: "ops-table" },
        h("thead", {}, h("tr", {}, h("th", {}, "Mount"), h("th", {}, "Used"))),
        h(
          "tbody",
          {},
          ...filesystems.map((fs) => h("tr", {}, h("td", {}, fs.mount), h("td", {}, `${fs.usedPercent}%`))),
        ),
      ),
    );
  }

  // Services: running + failed + configured status_services, grouped by category, with sort toggle
  const svcItems = report.services?.services;
  if (svcItems && svcItems.length > 0) {
    let sortMode: ServiceSortMode = "category";
    const filterInput = h("input", {
      class: "ops-input",
      type: "search",
      placeholder: "Filter services…",
      style: "max-width:220px",
    }) as HTMLInputElement;
    const sortBtn = h("button", { class: "btn btn-sm", type: "button" }, "Sort: Category") as HTMLButtonElement;
    const svcHost = h("div", {});

    const renderServices = () => {
      const needle = filterInput.value.trim().toLowerCase();
      const filtered = needle
        ? svcItems.filter(
            (s) =>
              s.name.toLowerCase().includes(needle) ||
              s.active.toLowerCase().includes(needle) ||
              classifyServiceCategory(s).toLowerCase().includes(needle),
          )
        : svcItems;
      const { failed, groups } = groupServicesByCategory(filtered, sortMode);
      const blocks: HTMLElement[] = [];
      if (failed.length > 0) {
        blocks.push(
          h(
            "div",
            { class: "ops-banner ops-banner--error", style: "margin:6px 0" },
            `Failed units (${failed.length}): ${failed.map((f) => f.name).join(", ")}`,
          ),
        );
      }
      for (const g of groups) {
        blocks.push(
          h("div", { class: "ops-meta", style: "margin:8px 0 4px;font-weight:600" }, `${g.category} (${g.items.length})`),
          h(
            "table",
            { class: "ops-table" },
            h("thead", {}, h("tr", {}, h("th", {}, "Unit"), h("th", {}, "State"), h("th", {}, "Description"))),
            h(
              "tbody",
              {},
              ...g.items.map((s) =>
                h(
                  "tr",
                  {},
                  h("td", {}, s.name),
                  h(
                    "td",
                    {},
                    h(
                      "span",
                      {
                        class: `ops-badge ${
                          s.active === "failed" ? "ops-badge-error" : s.active === "active" ? "ops-badge-ok" : ""
                        }`,
                      },
                      `${s.active}/${s.sub}`,
                    ),
                  ),
                  h("td", { class: "ops-meta" }, s.description),
                ),
              ),
            ),
          ),
        );
      }
      svcHost.replaceChildren(...blocks);
    };

    filterInput.addEventListener("input", renderServices);
    sortBtn.addEventListener("click", () => {
      sortMode = sortMode === "category" ? "name" : "category";
      sortBtn.textContent = sortMode === "category" ? "Sort: Category" : "Sort: Name (A–Z)";
      renderServices();
    });
    renderServices();

    panel.append(
      h(
        "div",
        { class: "ops-run-header", style: "margin-top:12px" },
        h(
          "h4",
          { class: "ops-section-title" },
          `Services (${report.services?.active ?? 0} active${report.services?.failed ? `, ${report.services.failed} failed` : ""})`,
        ),
        h("div", { class: "row-gap" }, sortBtn, filterInput),
      ),
      svcHost,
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
            h("tr", {}, h("td", {}, p.proto), h("td", {}, p.localAddr), h("td", { class: "ops-meta" }, p.process)),
          ),
        ),
      ),
    );
  }

  // Optional PM2: completely hidden when unavailable or empty (no placeholder)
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
