// Resource Monitor: live host/container metrics from SSE `monitor` events with
// an HTTP snapshot fallback, bounded sparklines, disks, network throughput,
// container resources and component health. OWNER: teammate `frontend-apps`.

import type { AppDefinition, AppContext } from "../../core/app";
import { clear, h } from "../../core/dom";
import {
  formatBytes,
  formatDuration,
  formatPercent,
  formatSpeed,
  relativeTime,
} from "../../core/format";
import { iconSvg } from "../../core/icons";
import {
  aggregateFleetSummaries,
  encodeScopeValue,
  formatAbsentMetric,
  getScope,
  parseScopeValue,
  subscribeScope,
  type GlobalScope,
} from "../../core/scope";
import {
  fetchFleetSummaries,
  listApprovals,
  listOpsAudit,
  type AttentionThresholds,
  type FleetNodeSummary,
  type OpsApproval,
  type OpsAuditRecord,
} from "../ops/api";
import { renderRadialGauge, type GaugeStatus } from "../../ui/radial-gauge";
import {
  card,
  emptyState,
  noticeBanner,
  pageHeader,
  segmentedControl,
  skeletonBlock,
  statTile,
  statusPill,
  tabsControl,
} from "../../ui/primitives";
import { renderUpdatesTab } from "../controlpanel/updates";
import type {
  ComponentHealth,
  MonitorDisk,
  MonitorSnapshot,
  Permissions,
} from "../../core/types";
import { sparkline } from "../../core/ui";
import { debounceTask, getRealtime, type RealtimeStore } from "../../core/realtime";
import { AppLifecycle, isAbortError } from "../../components/lifecycle";
import { banner, renderLoadFailure } from "../../components/states";

const SERIES_POINTS = 60;
const MIN_RENDER_GAP_MS = 1000;

// History ranges are UI-only view windows over backend rollups; the thresholds
// and status values themselves come from the API.
const HISTORY_RANGES = ["15m", "1h", "6h", "24h", "7d"] as const;
type HistoryRange = (typeof HISTORY_RANGES)[number];
interface HistoryPoint {
  ts: number;
  cpuPercent?: number | null;
  memUsedPercent?: number | null;
  load1?: number | null;
}

function kv(label: string, value: string): HTMLElement {
  return h(
    "div",
    { class: "mon-kv-row" },
    h("dt", { class: "mon-kv-label" }, label),
    h("dd", { class: "mon-kv-value" }, value),
  );
}

function historyChart(points: HistoryPoint[]): SVGElement {
  const valid = points.filter((p) => typeof p.cpuPercent === "number") as Array<HistoryPoint & { cpuPercent: number }>;
  const width = 640;
  const height = 160;
  const padL = 36;
  const padR = 12;
  const padT = 12;
  const padB = 24;
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
  svg.setAttribute("class", "mon-history-chart");
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", `CPU history, ${valid.length} points`);
  const t0 = points[0]?.ts ?? 0;
  const t1 = points[points.length - 1]?.ts ?? t0 + 1;
  const x = (ts: number) => padL + ((ts - t0) / Math.max(1, t1 - t0)) * (width - padL - padR);
  const y = (v: number) => padT + (1 - Math.min(100, Math.max(0, v)) / 100) * (height - padT - padB);
  for (const grid of [0, 25, 50, 75, 100]) {
    const line = document.createElementNS("http://www.w3.org/2000/svg", "line");
    line.setAttribute("x1", String(padL));
    line.setAttribute("x2", String(width - padR));
    line.setAttribute("y1", String(y(grid)));
    line.setAttribute("y2", String(y(grid)));
    line.setAttribute("class", "mon-history-axis");
    svg.append(line);
    const label = document.createElementNS("http://www.w3.org/2000/svg", "text");
    label.setAttribute("x", String(padL - 6));
    label.setAttribute("y", String(y(grid) + 3));
    label.setAttribute("text-anchor", "end");
    label.setAttribute("class", "mon-history-axis-label");
    label.textContent = `${grid}`;
    svg.append(label);
  }
  if (valid.length > 1) {
    const path = valid.map((p, i) => `${i === 0 ? "M" : "L"}${x(p.ts).toFixed(1)},${y(p.cpuPercent).toFixed(1)}`).join(" ");
    const line = document.createElementNS("http://www.w3.org/2000/svg", "path");
    line.setAttribute("d", path);
    line.setAttribute("class", "mon-history-line");
    svg.append(line);
    for (const p of valid) {
      const dot = document.createElementNS("http://www.w3.org/2000/svg", "circle");
      dot.setAttribute("cx", x(p.ts).toFixed(1));
      dot.setAttribute("cy", y(p.cpuPercent).toFixed(1));
      dot.setAttribute("r", "2");
      dot.setAttribute("class", "mon-history-dot");
      const title = document.createElementNS("http://www.w3.org/2000/svg", "title");
      title.textContent = `${new Date(p.ts).toLocaleTimeString()} CPU ${p.cpuPercent.toFixed(1)}%`;
      dot.append(title);
      svg.append(dot);
    }
  }
  return svg;
}

function buildHistoryTable(points: HistoryPoint[]): HTMLElement {
  const table = h("table", { class: "ui-table" });
  table.append(
    h("thead", {}, h("tr", {}, h("th", {}, "Time"), h("th", { class: "num" }, "CPU %"), h("th", { class: "num" }, "Memory %"), h("th", { class: "num" }, "Load 1m"))),
  );
  const tbody = h("tbody", {});
  for (const p of points.slice(-60)) {
    tbody.append(
      h(
        "tr",
        {},
        h("td", {}, new Date(p.ts).toLocaleTimeString()),
        h("td", { class: "num" }, p.cpuPercent !== null && p.cpuPercent !== undefined ? p.cpuPercent.toFixed(1) : "-"),
        h("td", { class: "num" }, p.memUsedPercent !== null && p.memUsedPercent !== undefined ? p.memUsedPercent.toFixed(1) : "-"),
        h("td", { class: "num" }, p.load1 !== null && p.load1 !== undefined ? p.load1.toFixed(2) : "-"),
      ),
    );
  }
  table.append(tbody);
  return h("div", { class: "ui-table-wrap" }, table);
}


/** `docker.changed` payload (docs/REALTIME.md). */
interface DockerChangedEvent {
  enabled?: boolean;
  available?: boolean;
  version?: string | null;
  reason?: string | null;
}

interface MetricCard {
  el: HTMLElement;
  value: HTMLElement;
  sub: HTMLElement;
  spark: HTMLElement;
  fill?: HTMLElement;
  warn?: HTMLElement;
}

interface MonitorSeries {
  cpu: number[];
  memory: number[];
  swap: number[];
  rx: number[];
  tx: number[];
}

class MonitorApp {
  private readonly ctx: AppContext;
  private readonly lc: AppLifecycle;
  private readonly contentHost: HTMLElement;
  private readonly bannerHost: HTMLElement;
  private readonly summaryHost: HTMLElement;
  private readonly disksHost: HTMLElement;
  private readonly componentsHost: HTMLElement;
  private readonly ticker: HTMLElement;
  private readonly staleBadge: HTMLElement;
  private readonly realtime: RealtimeStore;
  private readonly headerHost: HTMLElement;
  private readonly toolbarHost: HTMLElement;
  private readonly syncSnapshot: { run: () => void; cancel: () => void };
  private readonly accessCheck: { run: () => void; cancel: () => void };
  private localPermissions: Permissions | null = null;
  private denied = false;
  private lastAccessSignature = "";
  private lastPermissionsRef: unknown = undefined;

  private lastGood: MonitorSnapshot | null = null;
  private fleetSummaries: FleetNodeSummary[] = [];
  private fleetThresholds: AttentionThresholds | null = null;
  private fleetFetchedAt = 0;
  private fleetError: string | null = null;
  private updatesCleanup: (() => void) | null = null;
  private scope: GlobalScope = getScope();
  private nodeTab: "overview" | "monitor" | "services" | "approvals" | "activity" | "settings" = "monitor";
  private nodeApprovals: OpsApproval[] = [];
  private nodeAudit: OpsAuditRecord[] = [];
  private nodeTabLoadedFor: string | null = null;
  private localScopeOverride = false;
  private readonly scopeSelect: HTMLSelectElement;
  private readonly fleetHost: HTMLElement;
  private latestReceivedAt = 0;
  private unavailableReasonText = "";
  private fatalError: unknown = null;
  private paused = false;
  private layoutBuilt = false;
  private lastRenderAt = 0;
  private renderTimer = 0;
  private unsubMonitor: (() => void) | null = null;
  private monitorController: AbortController | null = null;
  private fallbackComponents: ComponentHealth[] | null = null;
  private disposed = false;

  private readonly series: MonitorSeries = { cpu: [], memory: [], swap: [], rx: [], tx: [] };
  private cardCpu: MetricCard | null = null;
  private cardMemory: MetricCard | null = null;
  private cardSwap: MetricCard | null = null;
  private cardLoad: MetricCard | null = null;
  private cardUptime: MetricCard | null = null;
  private cardRx: MetricCard | null = null;
  private cardTx: MetricCard | null = null;

  constructor(ctx: AppContext) {
    this.ctx = ctx;
    this.lc = new AppLifecycle(ctx);
    this.realtime = getRealtime(ctx.events);
    this.syncSnapshot = debounceTask(() => void this.refreshSnapshot(), 250);
    this.lc.add(() => this.syncSnapshot.cancel());

    // Single global Live indicator and Refresh live in the shell topbar; the
    // per-page Pause/Live controls and the duplicate "stale" badge were removed.
    this.ticker = h("span", { class: "mon-ticker small muted", role: "status", ariaLive: "polite" }, "");
    this.staleBadge = h("span", { class: "badge mon-stale hidden" }, "stale");

    this.scopeSelect = h("select", {
      class: "ops-select mon-scope-select",
      ariaLabel: "Resource Monitor scope",
    }) as HTMLSelectElement;
    const pInit = ctx.params as Record<string, unknown> | undefined;
    if (typeof pInit?.nodeId === "string" && pInit.nodeId) {
      this.scope = { kind: "node", nodeId: pInit.nodeId };
      this.localScopeOverride = true;
    }
    const initTab = pInit?.tab;
    if (
      initTab === "overview" ||
      initTab === "monitor" ||
      initTab === "services" ||
      initTab === "approvals" ||
      initTab === "activity" ||
      initTab === "settings"
    ) {
      this.nodeTab = initTab;
    }
    this.scopeSelect.addEventListener("change", () => {
      const next = parseScopeValue(this.scopeSelect.value);
      this.scope = next.kind === "hub" ? { kind: "fleet" } : next;
      this.localScopeOverride = true;
      const targetHash =
        this.scope.kind === "node"
          ? `#/nodes/${encodeURIComponent(this.scope.nodeId)}/monitor`
          : "#/monitor";
      if (window.location.hash !== targetHash) {
        window.location.hash = targetHash;
      }
      this.onScopeChanged();
    });

    this.headerHost = h("div", { class: "mon-header-host" });
    this.toolbarHost = h("div", { class: "mon-toolbar-host" });

    this.bannerHost = h("div", { class: "mon-banners" });
    this.fleetHost = h("div", { class: "mon-fleet-host" });
    this.summaryHost = h("div", { class: "mon-summary" });
    this.disksHost = h("section", { class: "mon-section" });
    this.componentsHost = h("section", { class: "mon-section" });
    this.contentHost = h(
      "div",
      { class: "app-content mon-content" },
      this.headerHost,
      this.toolbarHost,
      this.bannerHost,
      this.fleetHost,
      this.summaryHost,
      this.disksHost,
      this.componentsHost,
    );

    ctx.root.classList.add("monitor-app");
    ctx.root.append(this.contentHost);

    this.lc.add(() => {
      this.disposed = true;
      this.updatesCleanup?.();
      this.updatesCleanup = null;
      this.unsubMonitor?.();
      this.unsubMonitor = null;
      this.monitorController?.abort();
    });
    this.accessCheck = debounceTask(() => void this.onAccessChanged(), 150);
    this.lastAccessSignature = `${this.ctx.store.get().user?.id ?? 0}|${this.ctx.store.get().user?.role ?? ""}`;
    this.lastPermissionsRef = this.ctx.store.get().permissions ?? null;
    this.lc.add(() => this.accessCheck.cancel());
    this.lc.add(
      this.ctx.store.subscribe(() => {
        const state = this.ctx.store.get() as unknown as {
          permissions?: unknown;
          user?: { id?: number; role?: string } | null;
        };
        const permissionsRef = state.permissions ?? null;
        const signature = `${state.user?.id ?? 0}|${state.user?.role ?? ""}`;
        if (permissionsRef === this.lastPermissionsRef && signature === this.lastAccessSignature) return;
        this.lastPermissionsRef = permissionsRef;
        this.lastAccessSignature = signature;
        this.accessCheck.run();
      }),
    );
    this.lc.add(this.realtime.on("access.changed", () => this.accessCheck.run()));
    this.lc.add(
      subscribeScope((next) => {
        if (this.localScopeOverride) return;
        this.scope = next;
        this.renderScopeOptions();
        this.onScopeChanged();
      }),
    );
    ctx.onReopen((params) => {
      const p = params as Record<string, unknown> | undefined;
      const pNode = typeof p?.nodeId === "string" ? p.nodeId : "";
      const pTab = p?.tab;
      if (
        pTab === "overview" ||
        pTab === "monitor" ||
        pTab === "services" ||
        pTab === "approvals" ||
        pTab === "activity" ||
        pTab === "settings"
      ) {
        this.nodeTab = pTab;
      }
      if (pNode) {
        this.scope = { kind: "node", nodeId: pNode };
        this.localScopeOverride = true;
        this.renderScopeOptions();
        this.onScopeChanged();
      } else {
        this.renderFleetOrNode();
      }
    });
    const onVisibility = () => {
      if (this.disposed || this.paused) return;
      if (!document.hidden && this.scope.kind !== "hub") {
        void this.refreshFleet();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", onVisibility);
    this.lc.add(() => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", onVisibility);
    });
  }

  // ----------------------------------------------------------- access policy


  private readGrant(): { allowed: boolean; readOnly: boolean } {
    const state = this.ctx.store.get() as unknown as { permissions?: Permissions | null };
    const grant = state.permissions?.apps?.monitor ?? this.localPermissions?.apps?.monitor;
    if (grant) return { allowed: Boolean(grant.allowed), readOnly: Boolean(grant.readOnly) };
    // Resource Monitor is available to every authenticated user by default.
    return { allowed: true, readOnly: false };
  }

  private async onAccessChanged(): Promise<void> {
    if (this.disposed) return;
    const state = this.ctx.store.get() as unknown as { permissions?: Permissions | null };
    if (!state.permissions) {
      try {
        const me = await this.ctx.api.get<{ permissions?: Permissions }>("/api/auth/me");
        this.localPermissions = me.permissions ?? null;
      } catch {
        this.localPermissions = null;
      }
    }
    if (this.disposed) return;
    const grant = this.readGrant();
    if (!grant.allowed) {
      this.denied = true;
      this.renderDenied();
      return;
    }
    if (this.denied) {
      this.denied = false;
      this.layoutBuilt = false;
      this.buildLayout();
    }
    // Still allowed: refetch the snapshot/history for the new access scope.
    void this.refreshSnapshot();
    void this.loadAllHistory();
    this.scheduleRender();
  }

  private renderDenied(): void {
    this.paused = true;
    clear(this.contentHost);
    this.contentHost.appendChild(
      h(
        "div",
        { class: "app-access-state", role: "alert" },
        h("div", { class: "app-access-title" }, "Resource Monitor access changed"),
        h(
          "div",
          { class: "app-access-detail" },
          "Your access to Resource Monitor was revoked by a group policy change. Ask an administrator if you need access again.",
        ),
        (() => {
          const btn = h("button", { class: "btn btn-ghost", type: "button" }, "Back to Overview");
          btn.addEventListener("click", () => this.ctx.openApp("overview"));
          return btn;
        })(),
      ),
    );
    this.ticker.textContent = "Access changed";
    this.staleBadge.classList.add("hidden");
    this.layoutBuilt = false;
  }

  async start(): Promise<void> {
    this.ctx.setTitle("Resource Monitor");
    if (!this.ctx.store.get().permissions) {
      try {
        const me = await this.ctx.api.get<{ permissions?: Permissions }>("/api/auth/me");
        if (me.permissions) this.localPermissions = me.permissions;
      } catch {
        /* fall back to the default (monitor allowed) */
      }
    }
    if (!this.readGrant().allowed) {
      this.denied = true;
      this.renderDenied();
      return;
    }
    this.buildLayout();
    this.renderScopeOptions();
    this.subscribe();
    this.lc.setInterval(() => this.tick(), 1000);
    const onShellRefresh = () => {
      if (this.disposed || this.paused || document.hidden) return;
      void this.refreshFleet();
    };
    window.addEventListener("astermon:refresh", onShellRefresh);
    this.lc.add(() => window.removeEventListener("astermon:refresh", onShellRefresh));
    await this.refreshFleet();
    if (this.scope.kind === "hub") {
      this.scope = { kind: "fleet" };
    }
    this.renderFleetOrNode();
  }

  // ------------------------------------------------------------- data flow

  private subscribe(): void {
    this.unsubMonitor?.();
    this.unsubMonitor = this.realtime.on<MonitorSnapshot>("monitor", (snapshot) => {
      if (this.paused || this.disposed) return;
      this.onSample(snapshot);
    });
    this.lc.add(
      this.realtime.on("ops.fleet", () => {
        if (this.disposed || this.paused || document.hidden) return;
        if (this.scope.kind !== "hub") void this.refreshFleet();
      }),
    );
    this.lc.add(
      this.realtime.on("ops.node", () => {
        if (this.disposed || this.paused || document.hidden) return;
        if (this.scope.kind !== "hub") void this.refreshFleet();
      }),
    );
    this.lc.add(
      this.realtime.on<DockerChangedEvent>("docker.changed", (data) => {
        if (this.disposed || !data || typeof data !== "object") return;
        if (!this.paused && this.scope.kind === "hub") this.syncSnapshot.run();
      }),
    );
    this.lc.add(
      this.realtime.onResync(() => {
        if (this.disposed || this.paused) return;
        if (this.scope.kind === "hub") {
          void this.refreshSnapshot();
          void this.loadAllHistory();
        } else {
          void this.refreshFleet();
        }
      }),
    );
  }

  private renderScopeOptions(): void {
    const cur = encodeScopeValue(this.scope.kind === "hub" ? { kind: "fleet" } : this.scope);
    this.scopeSelect.replaceChildren(
      h("option", { value: "fleet" }, "Fleet (All nodes)"),
      ...this.fleetSummaries.map((n) =>
        h("option", { value: `node:${n.nodeId}` }, `${n.status === "online" ? "●" : n.status === "stale" ? "◐" : "○"} ${n.label}`),
      ),
    );
    const hasCur = Array.from(this.scopeSelect.options).some((o) => o.value === cur);
    this.scopeSelect.value = hasCur ? cur : "fleet";
  }

  private onScopeChanged(): void {
    if (this.disposed) return;
    if (this.scope.kind === "hub") {
      this.scope = { kind: "fleet" };
    }
    this.summaryHost.classList.add("hidden");
    this.disksHost.classList.add("hidden");
    this.componentsHost.classList.add("hidden");
    if (this.fleetSummaries.length === 0) {
      void this.refreshFleet();
    } else {
      this.renderFleetOrNode();
    }
  }

  private async refreshFleet(): Promise<void> {
    if (this.disposed || this.paused) return;
    try {
      const res = await fetchFleetSummaries(this.ctx.api, false);
      if (this.disposed) return;
      this.fleetSummaries = res.items ?? [];
      if (res.thresholds) this.fleetThresholds = res.thresholds;
      this.fleetFetchedAt = Date.now();
      this.fleetError = null;
      this.renderScopeOptions();
      if (this.scope.kind !== "hub") {
        this.renderFleetOrNode();
      }
    } catch (err) {
      if (this.disposed) return;
      this.fleetError = err instanceof Error ? err.message : "Failed to load fleet metrics";
      if (this.scope.kind !== "hub") {
        this.renderFleetOrNode();
      }
    }
  }

  private onSample(raw: unknown): void {
    if (!raw || typeof raw !== "object") return;
    const snapshot = raw as MonitorSnapshot;
    this.latestReceivedAt = Date.now();
    if (snapshot.ts && snapshot.ts > 0) this.latestReceivedAt = Date.now();
    if (snapshot.host) {
      this.lastGood = snapshot;
      this.unavailableReasonText = snapshot.unavailable ? snapshot.reason ?? "" : "";
      this.fatalError = null;
    } else if (snapshot.unavailable) {
      this.unavailableReasonText = snapshot.reason || "The monitor could not sample this host.";
    }
    this.scheduleRender();
  }

  private async refreshSnapshot(): Promise<void> {
    this.monitorController?.abort();
    this.monitorController = this.lc.trackController(new AbortController());
    const request = this.monitorController;
    try {
      const snapshot = await this.ctx.api.get<MonitorSnapshot>("/api/monitor/snapshot", undefined, {
        signal: request.signal,
      });
      if (request.signal.aborted || this.disposed) return;
      this.fatalError = null;
      this.onSample(snapshot);
    } catch (error) {
      if (isAbortError(error) || request.signal.aborted || this.disposed) return;
      if (!this.lastGood) {
        this.fatalError = error;
        this.renderFatal();
      } else {
        this.unavailableReasonText = `Sampling failed: ${error instanceof Error ? error.message : String(error)}`;
        this.renderBanners();
      }
    } finally {
      this.lc.releaseController(request);
    }
  }

  private async loadAllHistory(): Promise<void> {
    await Promise.all([this.loadHistory("cpu"), this.loadHistory("memory"), this.loadNetworkHistory()]);
  }

  /** /api/monitor/history supports cpu | mem | net; net fills both network cards. */
  private async loadNetworkHistory(): Promise<void> {
    try {
      const payload = await this.ctx.api.get<unknown>("/api/monitor/history", {
        metric: "network",
        points: SERIES_POINTS,
      });
      if (this.disposed) return;
      const { rx, tx } = parseNetworkHistory(payload);
      if (rx.length > 0) {
        this.series.rx.length = 0;
        this.series.rx.push(...rx.slice(-SERIES_POINTS));
      }
      if (tx.length > 0) {
        this.series.tx.length = 0;
        this.series.tx.push(...tx.slice(-SERIES_POINTS));
      }
    } catch {
      // History is an enhancement; the live series still renders without it.
    }
  }

  private async loadHistory(metric: "cpu" | "memory"): Promise<void> {
    try {
      const payload = await this.ctx.api.get<unknown>("/api/monitor/history", {
        metric,
        points: SERIES_POINTS,
      });
      if (this.disposed) return;
      const values = parseHistory(payload);
      if (values.length === 0) return;
      const target = this.series[metric];
      target.length = 0;
      target.push(...values.slice(-SERIES_POINTS));
    } catch {
      // History is an enhancement; the live series still renders without it.
    }
  }

  // --------------------------------------------------------------- timers

  private tick(): void {
    if (this.disposed) return;
    this.renderTicker();
    if (this.paused) return;
    if (!this.layoutBuilt && this.lastGood) this.buildLayout();
  }

  private isStale(): boolean {
    if (this.paused) return false;
    if (this.latestReceivedAt === 0) return true;
    const interval = this.lastGood?.intervalSecs ?? 5;
    const staleAfter = Math.max(15000, interval * 3 * 1000);
    return Date.now() - this.latestReceivedAt > staleAfter;
  }

  // ------------------------------------------------------------- rendering

  private scheduleRender(): void {
    if (this.paused || this.disposed) return;
    if (this.renderTimer) return;
    const wait = Math.max(0, MIN_RENDER_GAP_MS - (Date.now() - this.lastRenderAt));
    this.renderTimer = this.lc.setTimeout(() => {
      this.renderTimer = 0;
      this.lc.frame(() => {
        this.lastRenderAt = Date.now();
        this.renderNow();
      });
    }, wait);
  }

  private renderNow(): void {
    if (this.disposed || this.paused || this.denied) return;
    if (this.scope.kind !== "hub") {
      this.renderFleetOrNode();
      return;
    }
    clear(this.fleetHost);
    this.summaryHost.classList.remove("hidden");
    this.disksHost.classList.remove("hidden");
    this.componentsHost.classList.remove("hidden");
    if (!this.layoutBuilt) {
      if (this.lastGood) this.buildLayout();
      else return;
    }
    const snapshot = this.lastGood;
    if (!snapshot?.host) {
      this.renderTicker();
      return;
    }
    this.renderBanners();
    this.renderSummary(snapshot);
    this.renderDisks(snapshot.disks ?? []);
    const components = snapshot.components ?? this.fallbackComponents ?? [];
    this.renderComponents(components);
    this.renderTicker();
  }

  private renderFatal(): void {
    clear(this.contentHost);
    if (!this.fatalError) return;
    renderLoadFailure(this.contentHost, this.fatalError, {
      title: "Resource monitor unavailable",
      retry: () => {
        this.fatalError = null;
        void this.refreshSnapshot();
      },
    });
    this.layoutBuilt = false;
    this.cardCpu = null;
    this.cardMemory = null;
    this.cardSwap = null;
    this.cardLoad = null;
    this.cardUptime = null;
    this.cardRx = null;
    this.cardTx = null;
    this.renderTicker();
  }

  private buildLayout(): void {
    if (this.layoutBuilt) return;
    this.layoutBuilt = true;
    if (!this.contentHost.contains(this.bannerHost)) {
      this.contentHost.append(
        this.bannerHost,
        this.summaryHost,
        this.disksHost,
        this.componentsHost,
      );
    }
    clear(this.summaryHost);
    this.summaryHost.appendChild(
      h(
        "div",
        { class: "mon-section-intro" },
        h("div", { class: "mon-section-title" }, "Host resources"),
        h("div", { class: "small muted" }, "System-wide totals sampled from the host — not per-process values. Container usage is listed separately below."),
      ),
    );
    const grid = h("div", { class: "stat-grid mon-stat-grid" });
    this.cardCpu = this.createCard("cpu", "CPU", "CPU utilisation");
    this.cardMemory = this.createCard("memory", "Memory", "RAM usage");
    this.cardSwap = this.createCard("memory", "Swap", "Swap usage");
    this.cardLoad = this.createCard("monitor", "Load average", "1 · 5 · 15 minute load");
    this.cardUptime = this.createCard("clock", "Uptime", "Host system uptime");
    this.cardRx = this.createCard("arrowDown", "Network receive", "Inbound throughput");
    this.cardTx = this.createCard("arrowUp", "Network send", "Outbound throughput");
    for (const card of [this.cardCpu, this.cardMemory, this.cardSwap, this.cardLoad, this.cardUptime, this.cardRx, this.cardTx]) {
      if (card) grid.appendChild(card.el);
    }
    this.summaryHost.appendChild(grid);
    this.renderBanners();
  }

  private createCard(icon: string, label: string, hint: string): MetricCard {
    const value = h("div", { class: "stat-value" }, "—");
    const sub = h("div", { class: "stat-sub" }, hint);
    const spark = h("div", { class: "mon-spark" });
    const bar = h("div", { class: "progress mon-card-bar" });
    const fill = h("div", { class: "progress-bar" });
    fill.style.width = "0%";
    bar.appendChild(fill);
    const isBar = label === "Memory" || label === "Swap";
    const el = h(
      "div",
      { class: "stat-card mon-card" },
      h("div", { class: "stat-label" }, iconSvg(icon, 14), label),
      value,
      sub,
      isBar ? bar : null,
      spark,
    );
    return { el, value, sub, spark, fill: isBar ? fill : undefined };
  }

  private nodeGaugeStatus(n: FleetNodeSummary, key: "cpu" | "memory" | "disk"): GaugeStatus {
    const entry = n.metricStatuses?.[key];
    if (entry?.status === "ok") return "ok";
    if (entry?.status === "warning") return "warning";
    if (entry?.status === "critical") return "critical";
    if (entry?.status === "stale") return "stale";
    if (n.status === "offline") return "offline";
    if (n.status === "stale") return "stale";
    return "unknown";
  }

  private renderNodeCard(n: FleetNodeSummary): HTMLElement {
    const gauges = h("div", { class: "mon-node-gauges" });
    gauges.append(
      renderRadialGauge({
        label: "CPU",
        value: n.cpuPercent ?? null,
        unit: "%",
        statusOverride: this.nodeGaugeStatus(n, "cpu"),
        nodeStatus: n.status === "offline" || n.status === "stale" ? n.status : undefined,
      }),
      renderRadialGauge({
        label: "Memory",
        value: n.memUsedPercent ?? null,
        unit: "%",
        statusOverride: this.nodeGaugeStatus(n, "memory"),
        nodeStatus: n.status === "offline" || n.status === "stale" ? n.status : undefined,
      }),
      renderRadialGauge({
        label: "Disk",
        value: n.maxDiskPercent ?? null,
        unit: "%",
        subtitle: n.worstMount ?? undefined,
        statusOverride: this.nodeGaugeStatus(n, "disk"),
        nodeStatus: n.status === "offline" || n.status === "stale" ? n.status : undefined,
      }),
    );
    return h(
      "button",
      {
        type: "button",
        class: "mon-node-card",
        onClick: () => {
          window.location.hash = `#/nodes/${encodeURIComponent(n.nodeId)}/monitor`;
        },
      },
      h(
        "div",
        { class: "mon-node-card-head" },
        h("span", { class: "mon-node-card-title" }, n.label),
        statusPill({ status: n.status === "online" ? "online" : n.status === "stale" ? "stale" : "offline", label: n.status }),
      ),
      gauges,
    );
  }

  private renderHeader(): void {    clear(this.headerHost);
    const isFleet = this.scope.kind === "fleet";
    const scopedNodeId = this.scope.kind === "node" ? this.scope.nodeId : null;
    const node = scopedNodeId ? this.fleetSummaries.find((n) => n.nodeId === scopedNodeId) : null;
    const headerTitle = isFleet ? "Monitor" : node?.label ?? "Node monitor";
    const pillLabel = isFleet ? "Fleet" : "Node";
    this.headerHost.append(
      pageHeader({
        title: headerTitle,
        badge: statusPill({ status: "neutral", label: pillLabel }),
        subtitle: isFleet
          ? "Live resource usage for every node, grouped by node."
          : "Live gauges and history for this node.",
        actions: isFleet
          ? []
          : [
              h(
                "a",
                { class: "btn btn-sm", href: "#/monitor" },
                "All nodes",
              ),
            ],
      }),
    );
  }

  private renderFleetOrNode(): void {
    if (this.disposed || this.scope.kind === "hub") return;
    this.renderHeader();
    this.summaryHost.classList.add("hidden");
    this.disksHost.classList.add("hidden");
    this.componentsHost.classList.add("hidden");
    clear(this.fleetHost);
    this.updatesCleanup?.();
    this.updatesCleanup = null;
    clear(this.bannerHost);

    if (this.fleetError && this.fleetSummaries.length === 0) {
      this.fleetHost.appendChild(banner("error", this.fleetError));
      return;
    }

    if (this.fleetFetchedAt > 0) {
      this.ticker.textContent = `Fleet updated ${relativeTime(this.fleetFetchedAt)}`;
    }

    if (this.scope.kind === "fleet") {
      const agg = aggregateFleetSummaries(this.fleetSummaries);
      const summary = h(
        "div",
        { class: "ui-stat-grid mon-stat-cards" },
        statTile({
          label: "Nodes",
          value: `${agg.onlineCount}/${agg.totalNodes}`,
          detail: `${agg.onlineCount} online, ${agg.offlineCount} offline, ${agg.staleCount} stale`,
          tone: agg.offlineCount > 0 ? "warning" : "ok",
        }),
        statTile({
          label: "Average CPU",
          value: formatAbsentMetric(agg.avgCpuPercent, (v) => formatPercent(v)),
          detail: "Across reporting nodes",
        }),
        statTile({
          label: "Fleet memory",
          value: formatAbsentMetric(agg.memUsedPercent, (v) => formatPercent(v)),
          detail:
            agg.memUsedBytes !== null && agg.memTotalBytes !== null
              ? `${formatBytes(agg.memUsedBytes)} of ${formatBytes(agg.memTotalBytes)}`
              : "Not reported",
        }),
        statTile({
          label: "Peak disk",
          value: formatAbsentMetric(agg.maxDiskPercent, (v) => `${v}%`),
          detail: `${agg.failedServiceNodesCount} node(s) with failed services`,
          tone: agg.failedServiceNodesCount > 0 ? "warning" : "neutral",
        }),
      );
      this.fleetHost.appendChild(summary);

      const gridSection = h(
        "section",
        { class: "mon-section mon-node-grid-section" },
        h("h3", { class: "mon-section-title" }, "Nodes"),
      );
      if (this.fleetSummaries.length === 0) {
        gridSection.appendChild(
          emptyState({
            title: "No enrolled nodes",
            detail: "Enroll a node from Fleet to see its gauges here.",
          }),
        );
      } else {
        const cards = h("div", { class: "mon-node-grid" });
        for (const n of this.fleetSummaries) {
          cards.appendChild(this.renderNodeCard(n));
        }
        gridSection.appendChild(cards);
      }
      this.fleetHost.appendChild(gridSection);
      return;
    }

    const nodeId = this.scope.nodeId;
    const node = this.fleetSummaries.find((n) => n.nodeId === nodeId);
    if (!node) {
      this.fleetHost.appendChild(
        noticeBanner({ kind: "warning", message: `Node '${nodeId}' not found or not accessible.` }),
      );
      return;
    }

    if (this.nodeTabLoadedFor !== nodeId) {
      this.nodeTabLoadedFor = nodeId;
      void Promise.all([
        listApprovals(this.ctx.api, "pending")
          .then((all) => all.filter((a) => a.nodeId === nodeId))
          .catch(() => [] as OpsApproval[]),
        listOpsAudit(this.ctx.api, { nodeId }).catch(() => [] as OpsAuditRecord[]),
      ]).then(([apprs, audits]) => {
        if (this.disposed || this.scope.kind !== "node" || this.scope.nodeId !== nodeId) return;
        this.nodeApprovals = apprs;
        this.nodeAudit = audits;
        if (this.nodeTab === "approvals" || this.nodeTab === "activity") {
          this.renderFleetOrNode();
        }
      });
    }

    const nodeHeader = pageHeader({
      title: node.label,
      badge: statusPill({
        status: node.status === "online" ? "online" : node.status === "stale" ? "stale" : "offline",
        label: node.status,
      }),
      subtitle: `${node.osShort ?? "Linux"}${node.arch ? ` (${node.arch})` : ""} | Agent ${node.agentVersion ?? "unknown"}`,
      actions: [
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: () => {
              window.location.hash = "#/fleet";
            },
          },
          "Back to Fleet",
        ),
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm btn-primary",
            onClick: () => this.ctx.openApp("agent", { nodeId: node.nodeId }),
          },
          "Ask Ops Agent",
        ),
      ],
    });
    this.fleetHost.appendChild(nodeHeader);

    const tabs = tabsControl({
      label: "Node detail sections",
      activeId: this.nodeTab,
      tabs: [
        { id: "overview", label: "Overview" },
        { id: "monitor", label: "Monitor" },
        {
          id: "services",
          label: "Services",
          badge: (node.failedServiceCount ?? 0) > 0 ? node.failedServiceCount : null,
        },
        {
          id: "approvals",
          label: "Approvals",
          badge: this.nodeApprovals.length > 0 ? this.nodeApprovals.length : null,
        },
        { id: "activity", label: "Activity" },
        { id: "settings", label: "Settings" },
      ],
      onChange: (next) => {
        this.nodeTab = next;
        const targetHash =
          next === "overview"
            ? `#/nodes/${encodeURIComponent(nodeId)}`
            : `#/nodes/${encodeURIComponent(nodeId)}/${next}`;
        if (window.location.hash !== targetHash) {
          window.history.replaceState(null, "", targetHash);
        }
        this.renderFleetOrNode();
      },
    });
    this.fleetHost.appendChild(tabs);

    if (node.status !== "online") {
      const age = node.lastSeenAt ? relativeTime(node.lastSeenAt) : "unknown age";
      this.bannerHost.appendChild(
        banner("warning", `Node is ${node.status}. Showing last known cached values (stale: ${age}).`),
      );
    }

    if (this.nodeTab === "overview") {
      this.fleetHost.appendChild(
        h(
          "div",
          { class: "ui-stat-grid" },
          statTile({
            label: "Uptime",
            value: formatAbsentMetric(node.uptimeSecs, (v) => formatDuration(v)),
            detail: node.lastSeenAt ? `Last seen ${relativeTime(node.lastSeenAt)}` : "Never seen",
          }),
          statTile({
            label: "Failed Services",
            value: node.failedServiceCount !== null ? String(node.failedServiceCount) : "n/a",
            detail: (node.failedServiceCount ?? 0) > 0 ? (node.failedServiceNames ?? []).slice(0, 3).join(", ") : "None",
            tone: (node.failedServiceCount ?? 0) > 0 ? "warning" : "ok",
            onClick: () => {
              this.nodeTab = "services";
              this.renderFleetOrNode();
            },
          }),
          statTile({
            label: "Pending Approvals",
            value: String(this.nodeApprovals.length),
            detail: "Awaiting human decision",
            tone: this.nodeApprovals.length > 0 ? "warning" : "neutral",
            onClick: () => {
              this.nodeTab = "approvals";
              this.renderFleetOrNode();
            },
          }),
        ),
      );
      this.fleetHost.appendChild(
        card({
          title: "Resource Monitor",
          actions: [
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-primary",
                onClick: () => {
                  this.nodeTab = "monitor";
                  this.renderFleetOrNode();
                },
              },
              "Open Radial Gauges",
            ),
          ],
          body: [
            h(
              "p",
              { class: "ops-muted" },
              `CPU ${formatAbsentMetric(node.cpuPercent, (v) => formatPercent(v))} | Memory ${formatAbsentMetric(node.memUsedPercent, (v) => formatPercent(v))} | Disk ${node.worstMount ? `${node.worstMount} ${node.maxDiskPercent ?? "n/a"}%` : "n/a"}`,
            ),
          ],
        }),
      );
      return;
    }

    if (this.nodeTab === "services") {
      const failBody: HTMLElement[] = [];
      if (node.failedServiceCount === null) {
        failBody.push(emptyState({ title: "Services not reported", detail: "Upgrade astermon-node to report systemd status." }));
      } else if (node.failedServiceCount === 0) {
        failBody.push(emptyState({ title: "All systemd units healthy", detail: "No failed systemd services on this node." }));
      } else {
        const names = node.failedServiceNames ?? [];
        failBody.push(
          noticeBanner({
            kind: "warning",
            message: `${node.failedServiceCount} failed unit(s): ${names.join(", ") || "see journal"}`,
          }),
        );
      }
      this.fleetHost.appendChild(card({ title: "Systemd Services", body: failBody }));
      return;
    }

    if (this.nodeTab === "approvals") {
      if (this.nodeApprovals.length === 0) {
        this.fleetHost.appendChild(
          emptyState({
            title: "No pending approvals for this node",
            action: h(
              "button",
              { type: "button", class: "btn btn-sm", onClick: () => this.ctx.openApp("approvals", { nodeId }) },
              "Open Approvals Queue",
            ),
          }),
        );
      } else {
        for (const a of this.nodeApprovals) {
          this.fleetHost.appendChild(
            card({
              title: a.tool,
              badge: statusPill({ status: "warning", label: a.status }),
              actions: [
                h(
                  "button",
                  {
                    type: "button",
                    class: "btn btn-sm btn-primary",
                    onClick: () => this.ctx.openApp("approvals", { nodeId }),
                  },
                  "Review & Decide",
                ),
              ],
              body: [h("p", { class: "ops-muted" }, a.summary || `Requested ${relativeTime(a.createdAt)}`)],
            }),
          );
        }
      }
      return;
    }

    if (this.nodeTab === "activity") {
      if (this.nodeAudit.length === 0) {
        this.fleetHost.appendChild(emptyState({ title: "No recent node activity", detail: "Audited actions for this node will appear here." }));
      } else {
        this.fleetHost.appendChild(
          card({
            title: "Recent Node Activity",
            body: this.nodeAudit.slice(0, 15).map((ev) =>
              h(
                "div",
                { class: "ops-activity-row" },
                h("span", { class: "ops-muted" }, relativeTime(ev.ts)),
                statusPill({ status: "neutral", label: ev.status }),
                h("span", {}, `${ev.eventType}${ev.tool ? `: ${ev.tool}` : ""} - ${ev.summary}`),
              ),
            ),
          }),
        );
      }
      return;
    }

    if (this.nodeTab === "settings") {
      this.fleetHost.appendChild(
        card({
          title: "Node policy",
          actions: [
            h(
              "a",
              { class: "btn btn-sm", href: "#/settings/security", title: "Hub-wide security settings" },
              "Hub security",
            ),
          ],
          body: [
            h(
              "p",
              { class: "ui-card-desc" },
              "Read-only view of the policy the node reports. Change policy on the node host; the hub never edits it remotely.",
            ),
            h(
              "div",
              { class: "ui-stat-grid" },
              statTile({
                label: "Self-update",
                value: node.allowSelfUpdate === null ? "Not reported" : node.allowSelfUpdate ? "Allowed" : "Blocked",
                detail: "allow_self_update",
              }),
              statTile({
                label: "Mutating tools",
                value: node.mutateEnabled === null ? "Not reported" : node.mutateEnabled ? "Enabled" : "Read-only",
                detail: `${node.allowedToolsCount ?? 0} allowed tools`,
              }),
            ),
          ],
        }),
      );
      const updSection = h("div", {});
      this.updatesCleanup = renderUpdatesTab({ ctx: this.ctx, host: updSection, actions: h("div", {}) });
      this.fleetHost.appendChild(card({ title: "Node updates", body: [updSection] }));
      return;
    }

    const cpuHist = node.history.map((s) => s.cpuPercent).filter((v): v is number => typeof v === "number");
    const memHist = node.history.map((s) => s.memUsedPercent).filter((v): v is number => typeof v === "number");
    const loadHist = node.history.map((s) => s.load1).filter((v): v is number => typeof v === "number");

    const t = this.fleetThresholds;
    const statuses = node.metricStatuses ?? null;

    const nodeStatus: "online" | "stale" | "offline" =
      node.status === "offline" ? "offline" : node.status === "stale" ? "stale" : "online";
    const dataAge = node.lastSeenAt && nodeStatus !== "online" ? `Updated ${relativeTime(node.lastSeenAt)}` : null;

    const statusFor = (key: "cpu" | "memory" | "swap" | "disk" | "load"): GaugeStatus =>
      statuses?.[key]?.status ?? (nodeStatus === "offline" ? "offline" : "unknown");
    const reasonFor = (key: "cpu" | "memory" | "swap" | "disk" | "load"): string | null =>
      statuses?.[key]?.reason ?? (nodeStatus === "offline" ? null : node.metricErrors?.[key] ?? "thresholds_unavailable");

    const swapPct =
      node.swapUsedBytes !== null && node.swapTotalBytes !== null
        ? node.swapTotalBytes > 0
          ? (node.swapUsedBytes / node.swapTotalBytes) * 100
          : 0
        : null;

    const loadPerCore =
      node.load1 !== null && node.cores !== null && node.cores > 0 ? node.load1 / node.cores : null;
    const loadPct =
      loadPerCore !== null && t && t.loadPerCoreCrit > 0
        ? Math.min(100, (loadPerCore / t.loadPerCoreCrit) * 100)
        : null;

    const gauges = h(
      "div",
      { class: "mon-gauges-grid" },
      renderRadialGauge(
        {
          label: "CPU",
          value: node.cpuPercent,
          unit: "%",
          subtitle: node.cores !== null ? `${node.cores} cores` : "cores not reported",
          warnThreshold: t?.cpuWarnPct ?? null,
          critThreshold: t?.cpuCritPct ?? null,
          nodeStatus,
          statusOverride: statusFor("cpu"),
          reasonCode: node.cpuPercent === null ? reasonFor("cpu") : null,
          dataAge,
        },
        cpuHist.length >= 2 ? sparkline(cpuHist) : null,
      ),
      renderRadialGauge(
        {
          label: "Memory",
          value: node.memUsedPercent,
          unit: "%",
          subtitle:
            node.memUsedBytes !== null && node.memTotalBytes !== null
              ? `${formatBytes(node.memUsedBytes)} / ${formatBytes(node.memTotalBytes)}`
              : "memory not reported",
          warnThreshold: t?.memWarnPct ?? null,
          critThreshold: t?.memCritPct ?? null,
          nodeStatus,
          statusOverride: statusFor("memory"),
          reasonCode: node.memUsedPercent === null ? reasonFor("memory") : null,
          dataAge,
        },
        memHist.length >= 2 ? sparkline(memHist) : null,
      ),
      renderRadialGauge({
        label: "Swap",
        value: swapPct,
        unit: "%",
        subtitle:
          node.swapTotalBytes === 0
            ? "No swap configured"
            : node.swapUsedBytes !== null && node.swapTotalBytes !== null
              ? `${formatBytes(node.swapUsedBytes)} / ${formatBytes(node.swapTotalBytes)}`
              : "swap not reported",
        warnThreshold: t?.swapUsedWarnPct ?? null,
        critThreshold: null,
        nodeStatus,
        statusOverride: statusFor("swap"),
        reasonCode: swapPct === null ? reasonFor("swap") : null,
        dataAge,
      }),
      renderRadialGauge({
        label: "Disk",
        value: node.maxDiskPercent ?? null,
        unit: "%",
        subtitle:
          node.worstMount
            ? `${node.worstMount}${node.worstMountFreeBytes !== null && node.worstMountFreeBytes !== undefined ? ` (${formatBytes(node.worstMountFreeBytes)} free)` : ""}`
            : "storage not reported",
        warnThreshold: t?.diskWarnPct ?? null,
        critThreshold: t?.diskCritPct ?? null,
        nodeStatus,
        statusOverride: statusFor("disk"),
        reasonCode: node.maxDiskPercent === null ? reasonFor("disk") : null,
        dataAge,
      }),
      renderRadialGauge(
        {
          label: "Load",
          value: loadPct,
          displayValue: loadPerCore !== null ? `${loadPerCore.toFixed(2)}x` : undefined,
          subtitle:
            node.load1 !== null
              ? `${node.load1.toFixed(2)} / ${node.load5?.toFixed(2) ?? "-"} / ${node.load15?.toFixed(2) ?? "-"}${node.cores ? ` (${node.cores}c)` : ""}`
              : "load not reported",
          warnThreshold: t && t.loadPerCoreCrit > 0 ? (t.loadPerCoreWarn / t.loadPerCoreCrit) * 100 : null,
          critThreshold: t ? 100 : null,
          nodeStatus,
          statusOverride: statusFor("load"),
          reasonCode: loadPct === null ? reasonFor("load") : null,
          dataAge,
        },
        loadHist.length >= 2 ? sparkline(loadHist) : null,
      ),
    );
    this.fleetHost.appendChild(gauges);

    // Host summary as a real card.
    this.fleetHost.appendChild(
      card({
        title: "Host summary",
        body: [
          h(
            "dl",
            { class: "mon-kv" },
            kv("Uptime", formatAbsentMetric(node.uptimeSecs, (v) => formatDuration(v))),
            kv("OS", node.osShort || "Not reported"),
            kv("Kernel", node.kernelShort || "Not reported"),
            kv("Cores", node.cores ? String(node.cores) : "Not reported"),
            kv("Agent version", node.agentVersion || "Not reported"),
          ),
        ],
      }),
    );

    // Storage as a table with real column spacing.
    const storageBody: HTMLElement[] = [];
    if (!node.mounts || node.mounts.length === 0) {
      storageBody.push(emptyState({ title: "Storage not reported", detail: "This agent version does not report mounts." }));
    } else {
      const table = h("table", { class: "ui-table mon-storage-table" });
      table.append(
        h(
          "thead",
          {},
          h(
            "tr",
            {},
            h("th", {}, "Mount"),
            h("th", {}, "Filesystem"),
            h("th", { class: "num" }, "Used"),
            h("th", { class: "num" }, "Total"),
            h("th", { class: "num" }, "Free"),
            h("th", {}, "Usage"),
            h("th", {}, "Status"),
          ),
        ),
      );
      const tbody = h("tbody", {});
      const diskStatus = this.nodeGaugeStatus(node, "disk");
      for (const m of node.mounts) {
        const pct = m.usedPercent;
        const barPct = pct !== null ? Math.min(100, Math.max(0, pct)) : 0;
        tbody.append(
          h(
            "tr",
            {},
            h("td", { class: "mon-storage-mount", title: m.mount }, m.mount),
            h("td", { class: "mon-storage-fs", title: m.fsType ?? "" }, m.fsType || "unknown"),
            h("td", { class: "num" }, m.usedBytes !== null ? formatBytes(m.usedBytes) : "Not reported"),
            h("td", { class: "num" }, m.totalBytes !== null ? formatBytes(m.totalBytes) : "Not reported"),
            h("td", { class: "num" }, m.freeBytes !== null ? formatBytes(m.freeBytes) : "Not reported"),
            h(
              "td",
              { class: "mon-storage-usage" },
              h(
                "div",
                { class: "mon-usage" },
                h("span", { class: "mon-usage-value" }, pct !== null ? `${pct.toFixed(0)}%` : "Not reported"),
                h(
                  "div",
                  { class: "ui-progress", role: "progressbar", ariaValueNow: String(Math.round(barPct)), ariaValueMin: "0", ariaValueMax: "100" },
                  h("div", { class: `ui-progress-fill is-${diskStatus}`, style: `width:${barPct}%` }),
                ),
              ),
            ),
            h("td", {}, statusPill({ status: diskStatus === "ok" ? "ok" : diskStatus === "warning" ? "warning" : diskStatus === "critical" ? "critical" : "neutral", label: diskStatus })),
          ),
        );
      }
      table.append(tbody);
      storageBody.push(h("div", { class: "ui-table-wrap" }, table));
    }
    this.fleetHost.appendChild(card({ title: "Storage", body: storageBody }));

    // Failed services with an honest empty state.
    let failedBody: HTMLElement[];
    if (node.failedServiceCount === null) {
      failedBody = [emptyState({ title: "Not reported", detail: "This agent version does not report failed services." })];
    } else if (node.failedServiceCount === 0) {
      failedBody = [emptyState({ title: "No failed services", detail: "All systemd units are healthy on this node." })];
    } else {
      const names = node.failedServiceNames ?? [];
      failedBody = [
        h(
          "ul",
          { class: "mon-failed-list" },
          ...names.slice(0, 20).map((name) => h("li", {}, name)),
        ),
      ];
    }
    this.fleetHost.appendChild(card({ title: "Failed services", body: failedBody }));

    // Telemetry history: load 1h immediately with a segmented range control,
    // axes, tooltip and an accessible table fallback.
    const histState: { range: HistoryRange; points: HistoryPoint[]; loading: boolean; error: string | null } = {
      range: "1h",
      points: [],
      loading: true,
      error: null,
    };
    const histHost = h("div", { class: "mon-history-host" });
    const renderHistory = () => {
      clear(histHost);
      const rangeBar = segmentedControl<HistoryRange>({
        label: "History range",
        value: histState.range,
        options: HISTORY_RANGES.map((r) => ({ value: r, label: r })),
        onChange: (r) => {
          histState.range = r;
          void loadHistory();
          renderHistory();
        },
      });
      const head = h("div", { class: "mon-history-bar" }, rangeBar);
      histHost.append(head);
      if (histState.loading) {
        histHost.append(skeletonBlock(2));
        return;
      }
      if (histState.error) {
        histHost.append(
          noticeBanner({
            kind: "danger",
            message: histState.error,
            action: h("button", { type: "button", class: "btn btn-sm", onClick: () => void loadHistory() }, "Retry"),
          }),
        );
        return;
      }
      if (histState.points.length < 2) {
        histHost.append(emptyState({ title: "No history yet", detail: `No 1-minute rollup points in the ${histState.range} window.` }));
        return;
      }
      const pts = histState.points;
      const cpuValues = pts.map((p) => p.cpuPercent).filter((v): v is number => typeof v === "number");
      const svg = historyChart(pts);
      histHost.append(
        h(
          "figure",
          { class: "mon-history-figure" },
          svg,
          h(
            "figcaption",
            { class: "muted small" },
            `${histState.range} window, ${pts.length} points. Average CPU ${cpuValues.length ? (cpuValues.reduce((a, b) => a + b, 0) / cpuValues.length).toFixed(1) : "n/a"}%.`,
          ),
        ),
        // Accessible table fallback for the same data.
        h(
          "details",
          { class: "mon-history-table" },
          h("summary", { class: "small" }, "View history as a table"),
          buildHistoryTable(pts),
        ),
      );
    };
    async function loadHistoryTo(target: typeof histState, nodeId: string, api: AppContext["api"]): Promise<void> {
      target.loading = true;
      target.error = null;
      try {
        const res = await api.get<{ points: HistoryPoint[] }>(
          `/api/ops/nodes/${encodeURIComponent(nodeId)}/history?range=${target.range}`,
        );
        target.points = res.points ?? [];
      } catch (e) {
        target.error = e instanceof Error ? e.message : String(e);
      } finally {
        target.loading = false;
      }
    }
    const loadHistory = async () => {
      await loadHistoryTo(histState, node.nodeId, this.ctx.api);
      if (!this.disposed) renderHistory();
    };
    renderHistory();
    void loadHistory();
    this.fleetHost.appendChild(card({ title: "Telemetry history", body: [histHost] }));

    // Deep inspection with human labels; pm2_status hidden when PM2 is absent.
    const deepBody: HTMLElement[] = [];
    deepBody.push(
      h(
        "p",
        { class: "ui-card-desc" },
        "Each run is a signed, read-only tool call and is recorded in the audit log.",
      ),
    );
    const deepBar = h("div", { class: "mon-deep-grid" });
    const deepOut = h("div", { class: "mon-deep-output muted small" }, "Pick a check to run it on this node.");
    const pm2Present = ((node as unknown as { supportedTools?: string[] }).supportedTools ?? []).includes("pm2_status");
    const deepTools: Array<{ id: string; label: string; description: string; args?: Record<string, unknown> }> = [
      { id: "top_processes", label: "Top processes", description: "Highest CPU and memory processes." },
      { id: "listening_ports", label: "Listening ports", description: "Ports open on this node." },
      { id: "service_status", label: "Node service", description: "Status of astermon-node.service.", args: { unit: "astermon-node.service" } },
      { id: "journal_read", label: "Journal tail", description: "Recent lines from the system journal.", args: { lines: 40 } },
    ];
    if (pm2Present) {
      deepTools.push({ id: "pm2_status", label: "PM2 processes", description: "Managed PM2 process list." });
    }
    for (const tool of deepTools) {
      const btn = h(
        "button",
        { type: "button", class: "mon-deep-tool", title: tool.description },
        h("span", { class: "mon-deep-label" }, tool.label),
        h("span", { class: "mon-deep-desc muted small" }, tool.description),
      );
      btn.addEventListener("click", () => {
        deepOut.textContent = `Running ${tool.label}...`;
        void this.ctx.api
          .post<{ state: string; message?: string; result?: { stdout?: string; stderr?: string; error?: string; data?: unknown } }>(
            `/api/ops/nodes/${encodeURIComponent(node.nodeId)}/deep-tool`,
            { tool: tool.id, args: tool.args ?? {} },
          )
          .then((res) => {
            if (res.state === "not_supported" || res.state === "not_allowed_by_policy") {
              deepOut.replaceChildren(banner("warning", res.message || res.state));
              return;
            }
            const text =
              res.result?.stdout ||
              (res.result?.data ? JSON.stringify(res.result.data, null, 2) : "") ||
              res.result?.error ||
              res.result?.stderr ||
              "Completed with empty output.";
            deepOut.replaceChildren(h("pre", { class: "ops-pre" }, text));
          })
          .catch((e) => {
            deepOut.replaceChildren(banner("error", e instanceof Error ? e.message : String(e)));
          });
      });
      deepBar.appendChild(btn);
    }
    deepBody.push(deepBar, deepOut);
    this.fleetHost.appendChild(card({ title: "Deep inspection", body: deepBody }));

    // Node updates live on the Settings tab in 0.16.1; keep the section only
    // when explicitly requested by an older link.
  }


  private renderBanners(): void {
    clear(this.bannerHost);
    if (this.paused) {
      this.bannerHost.appendChild(
        banner("info", "Live updates paused", "Values stay frozen until you resume. The server keeps sampling in the background."),
      );
    }
    if (this.unavailableReasonText && !this.paused) {
      this.bannerHost.appendChild(
        banner("warning", "Monitoring is degraded", this.unavailableReasonText),
      );
    }
    if (!this.paused && this.latestReceivedAt > 0 && this.isStale()) {
      const retry = h("button", { class: "btn btn-ghost btn-sm", type: "button" }, "Retry now");
      retry.addEventListener("click", () => void this.refreshSnapshot());
      this.bannerHost.appendChild(
        banner(
          "warning",
          "Live metrics are stale",
          `No sample has arrived for ${relativeTime(this.latestReceivedAt).replace(" ago", "")}. The dashboard shows the last known values.`,
          retry,
        ),
      );
    }
    if (!this.paused && !this.ctx.events.isConnected && this.latestReceivedAt > 0) {
      this.bannerHost.appendChild(
        banner("info", "Live connection interrupted", "The event stream is reconnecting; a polling fallback runs every 5 seconds."),
      );
    }
  }

  private renderTicker(): void {
    if (this.paused) {
      this.ticker.textContent = "Updates paused";
      this.staleBadge.classList.add("hidden");
      return;
    }
    const stale = this.isStale();
    this.staleBadge.classList.toggle("hidden", !stale);
    if (this.latestReceivedAt === 0) {
      this.ticker.textContent = "Waiting for first sample…";
      return;
    }
    const interval = this.lastGood?.intervalSecs ?? 0;
    this.ticker.textContent = `Updated ${relativeTime(this.latestReceivedAt)}${interval > 0 ? ` · every ${interval}s` : ""}${
      stale ? " · stale" : ""
    }`;
  }

  private renderSummary(snapshot: MonitorSnapshot): void {
    const host = snapshot.host;
    if (!host) return;
    const cpu = clampPercent(host.cpuPercent);
    this.updateCard(this.cardCpu, formatPercent(cpu, 1), `${host.cpuCores} core(s) · 1m load ${formatLoad(host.loadAvg, 0, 1)}`, pushSeries(this.series.cpu, cpu));
    if (this.cardLoad) {
      const load = host.loadAvg ?? [];
      this.cardLoad.value.textContent = load[0] !== undefined && Number.isFinite(load[0]) ? load[0].toFixed(2) : "—";
      this.cardLoad.sub.textContent = `5 min ${formatLoad(load, 1, 2)} · 15 min ${formatLoad(load, 2, 3)}`;
    }
    if (this.cardUptime) {
      this.cardUptime.value.textContent = formatDuration(host.uptimeSecs);
      this.cardUptime.sub.textContent = "Host system uptime";
    }
    const memoryPercent = host.memoryTotal > 0 ? clampPercent((host.memoryUsed / host.memoryTotal) * 100) : 0;
    this.updateCard(
      this.cardMemory,
      formatPercent(memoryPercent, 1),
      `${formatBytes(host.memoryUsed)} of ${formatBytes(host.memoryTotal)}`,
      pushSeries(this.series.memory, memoryPercent),
      memoryPercent / 100,
    );
    const swapPercent = host.swapTotal > 0 ? clampPercent((host.swapUsed / host.swapTotal) * 100) : 0;
    this.updateCard(
      this.cardSwap,
      host.swapTotal > 0 ? formatPercent(swapPercent, 1) : "—",
      host.swapTotal > 0 ? `${formatBytes(host.swapUsed)} of ${formatBytes(host.swapTotal)}` : "No swap configured",
      pushSeries(this.series.swap, swapPercent),
      host.swapTotal > 0 ? swapPercent / 100 : 0,
    );
    const network = snapshot.network;
    this.updateCard(
      this.cardRx,
      formatSpeed(network?.rxBytesPerSec),
      `received ${formatBytes(network?.rxTotal)} total`,
      pushSeries(this.series.rx, network?.rxBytesPerSec ?? 0),
    );
    this.updateCard(
      this.cardTx,
      formatSpeed(network?.txBytesPerSec),
      `sent ${formatBytes(network?.txTotal)} total`,
      pushSeries(this.series.tx, network?.txBytesPerSec ?? 0),
    );
  }

  private updateCard(
    card: MetricCard | null,
    value: string,
    sub: string,
    series: number[],
    barFraction?: number,
  ): void {
    if (!card) return;
    card.value.textContent = value;
    card.sub.textContent = sub;
    if (card.fill && barFraction !== undefined) {
      const clamped = Math.min(1, Math.max(0, barFraction));
      card.fill.style.width = `${(clamped * 100).toFixed(1)}%`;
      card.fill.classList.toggle("is-error", clamped > 0.9);
    }
    clear(card.spark);
    if (series.length > 1) {
      card.spark.appendChild(sparkline(series, { width: 168, height: 34, color: "var(--accent)" }));
    }
  }

  private renderDisks(disks: MonitorDisk[]): void {
    clear(this.disksHost);
    const header = h(
      "div",
      { class: "mon-section-head" },
      h("h3", { class: "mon-section-title" }, "Disks"),
      h("span", { class: "small muted" }, "Filesystem capacity"),
    );
    this.disksHost.appendChild(header);
    if (disks.length === 0) {
      this.disksHost.appendChild(h("div", { class: "mon-empty small muted" }, "No disk information reported by the monitor."));
      return;
    }
    const head = h(
      "tr",
      {},
      h("th", {}, "Mount"),
      h("th", { class: "mon-col-fs" }, "Filesystem"),
      h("th", { class: "num" }, "Used"),
      h("th", { class: "num" }, "Total"),
      h("th", { class: "num" }, "Free"),
      h("th", { class: "mon-col-usage" }, "Usage"),
    );
    const body = h("tbody");
    for (const disk of disks.slice(0, 50)) {
      const total = Number(disk.totalBytes) || 0;
      const used = Number(disk.usedBytes) || 0;
      const percent = total > 0 ? Math.min(100, Math.max(0, (used / total) * 100)) : 0;
      const fill = h("div", { class: "progress-bar" });
      fill.style.width = `${percent.toFixed(1)}%`;
      body.appendChild(
        h(
          "tr",
          {},
          h("td", { class: "mono" }, disk.mount),
          h("td", { class: "mon-col-fs mono small muted" }, disk.filesystem ?? "—"),
          h("td", { class: "num" }, formatBytes(used)),
          h("td", { class: "num" }, formatBytes(total)),
          h("td", { class: "num" }, formatBytes(Math.max(0, total - used))),
          h(
            "td",
            { class: "mon-col-usage" },
            h("div", { class: "mon-disk-usage" }, h("div", { class: "progress" }, fill), h("span", { class: "small" }, formatPercent(percent, 0))),
          ),
        ),
      );
    }
    this.disksHost.appendChild(
      h("div", { class: "table-wrap mon-table-wrap" }, h("table", { class: "table" }, h("thead", {}, head), body)),
    );
  }

  private renderComponents(components: ComponentHealth[]): void {
    clear(this.componentsHost);
    this.componentsHost.appendChild(
      h(
        "div",
        { class: "mon-section-head" },
        h("h3", { class: "mon-section-title" }, "Components"),
        h("span", { class: "small muted" }, "Internal service health"),
      ),
    );
    if (components.length === 0) {
      this.componentsHost.appendChild(h("div", { class: "mon-empty small muted" }, "No component health information reported."));
      return;
    }
    const list = h("div", { class: "mon-components" });
    for (const component of components.slice(0, 50)) {
      list.appendChild(
        h(
          "div",
          { class: "mon-component" },
          h("span", { class: `badge ${componentStatusClass(component.status)}` }, component.status),
          h("span", { class: "mon-component-name" }, component.name || component.id),
          h("span", { class: "small muted mon-component-detail" }, component.detail || ""),
        ),
      );
    }
    this.componentsHost.appendChild(list);
  }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function clampPercent(value: number | undefined | null): number {
  if (value === undefined || value === null || Number.isNaN(value)) return 0;
  return Math.min(100, Math.max(0, value));
}

function formatLoad(load: number[] | undefined, from = 0, to = 3): string {
  if (!load || load.length === 0) return "—";
  return load
    .slice(from, to)
    .map((value) => (Number.isFinite(value) ? value.toFixed(2) : "—"))
    .join(" · ");
}

function pushSeries(series: number[], value: number): number[] {
  series.push(Number.isFinite(value) ? value : 0);
  while (series.length > SERIES_POINTS) series.shift();
  return series;
}

function parseHistory(payload: unknown): number[] {
  if (Array.isArray(payload)) {
    const values: number[] = [];
    for (const entry of payload) {
      const value =
        typeof entry === "number"
          ? entry
          : entry && typeof entry === "object"
            ? Number((entry as Record<string, unknown>).value ?? (entry as Record<string, unknown>).percent)
            : Number.NaN;
      if (Number.isFinite(value)) values.push(value);
    }
    return values;
  }
  if (payload && typeof payload === "object") {
    const record = payload as Record<string, unknown>;
    for (const key of ["points", "values", "history", "data", "samples"]) {
      const candidate = record[key];
      if (Array.isArray(candidate)) return parseHistory(candidate);
    }
  }
  return [];
}

function parseNetworkHistory(payload: unknown): { rx: number[]; tx: number[] } {
  const entries = historyEntries(payload);
  const rx: number[] = [];
  const tx: number[] = [];
  for (const entry of entries) {
    if (!entry || typeof entry !== "object") continue;
    const record = entry as Record<string, unknown>;
    const rxValue = Number(record.rxBytesPerSec ?? record.rx);
    const txValue = Number(record.txBytesPerSec ?? record.tx);
    if (Number.isFinite(rxValue)) rx.push(rxValue);
    if (Number.isFinite(txValue)) tx.push(txValue);
  }
  return { rx, tx };
}

function historyEntries(payload: unknown): unknown[] {
  if (Array.isArray(payload)) return payload;
  if (payload && typeof payload === "object") {
    const record = payload as Record<string, unknown>;
    for (const key of ["points", "values", "history", "data", "samples"]) {
      const candidate = record[key];
      if (Array.isArray(candidate)) return candidate;
    }
  }
  return [];
}

function componentStatusClass(status: string): string {
  switch (status) {
    case "ok":
      return "ok";
    case "warning":
      return "warn";
    case "error":
      return "error";
    default:
      return "";
  }
}

// ---------------------------------------------------------------------------

export const monitorApp: AppDefinition = {
  id: "monitor",
  name: "Resource Monitor",
  icon: "monitor",
  description: "Live CPU, memory, disk and network metrics",
  singleton: true,
  defaultSize: { w: 1020, h: 680 },
  minSize: { w: 380, h: 320 },
  async mount(ctx: AppContext) {
    const app = new MonitorApp(ctx);
    await app.start();
  },
};
