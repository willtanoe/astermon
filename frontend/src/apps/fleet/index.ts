// Fleet window (Part C): clickable header counts, sortable node table, row actions,
// tabbed node detail (Overview, Resources, Services, Activity, Policy), and step-by-step add-node flow.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatBytes, formatDateTime, formatDuration, formatPercent, relativeTime } from "../../core/format";
import { formatAbsentMetric, getScope, subscribeScope } from "../../core/scope";
import {
  createEnrollmentToken,
  fetchFleetSummaries,
  fetchNodeStatus,
  formatCountdown,
  listApprovals,
  listOpsAudit,
  listPendingEnrollmentTokens,
  renameOpsNode,
  revokeOpsNode,
  revokePendingEnrollmentToken,
  type CreatedEnrollmentToken,
  type FleetNodeSummary,
  type NodeStatusReport,
  type OpsAuditRecord,
  type PendingEnrollmentToken,
} from "../ops/api";
import {
  computeFleetCounts,
  filterAndSortFleet,
  fullestMountLabel,
  type FleetFilter,
  type FleetSortField,
} from "./logic";
import { renderNodeStatusPanel } from "./status";
import { renderUpdatesTab } from "../controlpanel/updates";

export type NodeInstallCommandResult =
  | { kind: "release"; version: string; command: string }
  | { kind: "non_release"; reportedVersion: string; message: string };

export function buildNodeInstallCommand(opts: {
  version: string;
  hubUrl?: string;
  token?: string;
  hubFingerprint?: string;
  enableSelfUpdate?: boolean;
}): NodeInstallCommandResult {
  const reported = (opts.version || "").trim();
  const rawVersion = reported.replace(/^v/, "");
  if (!/^\d+\.\d+\.\d+$/.test(rawVersion)) {
    const displayVersion = reported || "unknown";
    return {
      kind: "non_release",
      reportedVersion: displayVersion,
      message: `No release install command available: hub reports version '${displayVersion}' (only exact X.Y.Z release versions have matching GitHub Release tarballs). Build a static tarball with scripts/build-node.sh and pass --tarball, --sha256, and --token-stdin to deploy/install-node.sh.`,
    };
  }
  const resolvedHubUrl =
    opts.hubUrl ??
    (typeof window !== "undefined" && window.location?.origin ? window.location.origin : "");
  const tokenStep = opts.token
    ? `printf '%s\\n' '${opts.token}'`
    : `read -rsp "Enrollment token: " tok; echo; printf '%s\\n' "$tok"`;
  const fpArg = opts.hubFingerprint ? ` --hub-fingerprint '${opts.hubFingerprint}'` : "";
  const selfUpdateArg = opts.enableSelfUpdate ? " --enable-self-update" : "";
  const rootHelper =
    `run_as_root() { if [ "$(id -u)" -eq 0 ]; then "$@"; elif command -v sudo >/dev/null 2>&1; then sudo "$@"; else echo "Root privileges or sudo are required to install astermon-node." >&2; return 1; fi; }`;
  const command =
    `( set -euo pipefail; arch=$(uname -m); ver="${rawVersion}"; pkg="astermon-node-\${ver}-linux-\${arch}.tar.gz"; base="https://github.com/willtanoe/astermon/releases/download/v\${ver}"; tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT; curl -fsSL "\${base}/\${pkg}" -o "$tmp/\${pkg}"; curl -fsSL "\${base}/SHA256SUMS" -o "$tmp/SHA256SUMS"; (cd "$tmp" && sha256sum --check --ignore-missing --strict SHA256SUMS); pkg_sha=$(awk -v p="$pkg" '$2==p {print $1}' "$tmp/SHA256SUMS"); tar -xzf "$tmp/\${pkg}" -C "$tmp" --strip-components=1 --wildcards "*/install-node.sh"; ${rootHelper}; ${tokenStep} | run_as_root bash "$tmp/install-node.sh" --hub-url "${resolvedHubUrl}"${fpArg} --tarball "$tmp/\${pkg}" --sha256 "$pkg_sha"${selfUpdateArg} --token-stdin )`;
  return { kind: "release", version: rawVersion, command };
}

import { isSemverNewer } from "../../core/scope";
export { isSemverNewer };

type DetailTab = "overview" | "resources" | "services" | "activity" | "policy";

class FleetView {
  private items: FleetNodeSummary[] = [];
  private latestVersion: string | null = null;
  private pendingApprovalsCount = 0;
  private pendingTokens: PendingEnrollmentToken[] = [];
  private selectedNodeId: string | null = null;
  private selectedReport: NodeStatusReport | null = null;
  private selectedAudit: OpsAuditRecord[] = [];
  private detailTab: DetailTab = "overview";
  private fleetTab: "nodes" | "updates" = "nodes";
  private updatesCleanup: (() => void) | null = null;
  private statusLoading = false;
  private autoRefresh = true;
  private refreshTimer: number | null = null;
  private createdToken: CreatedEnrollmentToken | null = null;
  private enableSelfUpdateOpt = false;
  private waitingForLabel: string | null = null;
  private connectedNodeName: string | null = null;
  private filter: FleetFilter = "all";
  private search = "";
  private sortBy: FleetSortField = "label";
  private sortDir: "asc" | "desc" = "asc";
  private loading = true;
  private forbidden = false;
  private errorMsg: string | null = null;
  private confirmRevokeNode: FleetNodeSummary | null = null;
  private renameNodeTarget: FleetNodeSummary | null = null;
  private destroyed = false;
  private unsubs: Array<() => void> = [];

  private labelInput!: HTMLInputElement;
  private selfUpdateCheck!: HTMLInputElement;
  private searchInput!: HTMLInputElement;
  private tokenBox!: HTMLElement;
  private pendingTokensHost!: HTMLElement;
  private headerHost!: HTMLElement;
  private tableHost!: HTMLElement;
  private detailHost!: HTMLElement;
  private dialogHost!: HTMLElement;
  private nodesPane!: HTMLElement;
  private updatesPane!: HTMLElement;
  private fleetTabsBar!: HTMLElement;
  private hubBannerHost!: HTMLElement;

  constructor(private readonly ctx: AppContext) {}

  private openApp(appId: string, params?: Record<string, unknown>): void {
    const globalApi = (window as unknown as { astermon?: { openApp?: (id: string, p?: Record<string, unknown>) => void } }).astermon;
    globalApi?.openApp?.(appId, params);
  }

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-fleet-app");

    const pInit = this.ctx.params as Record<string, unknown> | undefined;
    if (pInit?.tab === "updates") {
      this.fleetTab = "updates";
    }
    const initFilter = pInit?.filter;
    if (initFilter === "online" || initFilter === "offline" || initFilter === "stale" || initFilter === "outdated" || initFilter === "failed") {
      this.filter = initFilter;
    }
    const initNode = typeof pInit?.nodeId === "string" ? pInit.nodeId : "";
    if (initNode) {
      this.selectedNodeId = initNode;
    } else {
      const gs = getScope();
      if (gs.kind === "node") this.selectedNodeId = gs.nodeId;
    }

    const form = h("form", { class: "ops-toolbar" });
    this.labelInput = h("input", {
      type: "text",
      class: "ops-input",
      placeholder: "New node label (e.g. web-01)",
      ariaLabel: "New node label",
    });
    this.selfUpdateCheck = h("input", { type: "checkbox" }) as HTMLInputElement;
    this.selfUpdateCheck.addEventListener("change", () => {
      this.enableSelfUpdateOpt = this.selfUpdateCheck.checked;
      this.renderTokenBox();
    });
    const selfUpdateLabel = h(
      "label",
      { class: "row-gap small", style: "cursor:pointer" },
      this.selfUpdateCheck,
      "Enable self-update on this node",
    );
    const enrollBtn = h("button", { type: "submit", class: "btn btn-primary btn-sm" }, "Create Enrollment Token");
    const refreshBtn = h("button", { type: "button", class: "btn btn-sm" }, "Refresh");
    refreshBtn.addEventListener("click", () => void this.load(true));
    const autoCheck = h("input", { type: "checkbox", checked: true }) as HTMLInputElement;
    autoCheck.addEventListener("change", () => {
      this.autoRefresh = autoCheck.checked;
    });
    const autoLabel = h(
      "label",
      { class: "row-gap small muted", style: "margin-left:auto;cursor:pointer" },
      autoCheck,
      "Auto-refresh (30s)",
    );

    form.append(this.labelInput, selfUpdateLabel, enrollBtn, refreshBtn, autoLabel);
    form.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      void this.handleCreateToken();
    });

    const filterBar = h("div", { class: "ops-toolbar ops-fleet-filters" });
    this.searchInput = h("input", {
      type: "search",
      class: "ops-input",
      placeholder: "Filter by node label or ID...",
      ariaLabel: "Search nodes",
    });
    this.searchInput.addEventListener("input", () => {
      this.search = this.searchInput.value;
      this.renderTable();
    });
    filterBar.append(this.searchInput);

    this.headerHost = h("div", { class: "ops-fleet-summary" });
    this.tokenBox = h("div", { class: "ops-banner ops-banner--ok hidden" });
    this.pendingTokensHost = h("div", { class: "ops-fleet-pending-tokens" });
    this.dialogHost = h("div", { class: "ops-fleet-dialogs" });
    this.tableHost = h("div", { class: "ops-fleet-table-host" });
    this.detailHost = h("div", { class: "ops-fleet-status" });
    this.hubBannerHost = h("div", {});
    this.fleetTabsBar = h("div", { class: "ops-tabs", role: "tablist" });
    this.nodesPane = h(
      "div",
      {},
      form,
      this.tokenBox,
      this.pendingTokensHost,
      this.dialogHost,
      this.headerHost,
      filterBar,
      this.tableHost,
      this.detailHost,
    );
    this.updatesPane = h("div", { class: "ops-fleet-updates-pane hidden" });

    root.append(this.hubBannerHost, this.fleetTabsBar, this.nodesPane, this.updatesPane);
    this.renderFleetTabs();
    this.renderHubBanner();

    this.unsubs.push(
      this.ctx.events.on("ops.fleet", () => void this.load(false)),
      this.ctx.events.on("ops.node", () => void this.load(false)),
      this.ctx.events.on("ops.approval", () => void this.load(false)),
      this.ctx.events.on("ops.release", () => void this.load(false)),
      subscribeScope((gs) => {
        this.renderHubBanner();
        if (gs.kind === "node") {
          this.selectedNodeId = gs.nodeId;
          this.renderTable();
          void this.loadNodeDetail(gs.nodeId, false);
        }
      }),
    );

    this.ctx.onReopen((params) => {
      const p = params as Record<string, unknown> | undefined;
      if (p?.tab === "updates") {
        this.switchFleetTab("updates");
      } else if (p?.tab === "nodes") {
        this.switchFleetTab("nodes");
      }
      if (typeof p?.filter === "string") {
        const f = p.filter;
        if (f === "all" || f === "online" || f === "offline" || f === "stale" || f === "outdated" || f === "failed") {
          this.filter = f;
        }
      }
      if (typeof p?.nodeId === "string" && p.nodeId) {
        this.selectedNodeId = p.nodeId;
        void this.loadNodeDetail(p.nodeId, false);
      }
      this.renderHeader();
      this.renderTable();
    });

    this.refreshTimer = window.setInterval(() => {
      if (this.autoRefresh && !document.hidden) {
        void this.load(false);
      }
    }, 30_000);
    if (this.fleetTab === "updates") {
      this.switchFleetTab("updates");
    }
    void this.load(false);
  }

  private renderHubBanner(): void {
    clear(this.hubBannerHost);
    if (getScope().kind === "hub") {
      this.hubBannerHost.append(
        h(
          "div",
          { class: "ops-banner ops-banner--info" },
          h("span", {}, "Fleet scope is for managed nodes only. Hub health and Hub updates live in #/hub."),
          h(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              onClick: () => this.ctx.openApp("hub"),
            },
            "Open Hub",
          ),
        ),
      );
    }
  }

  private renderFleetTabs(): void {
    clear(this.fleetTabsBar);
    const makeTab = (id: "nodes" | "updates", label: string) =>
      h(
        "button",
        {
          type: "button",
          role: "tab",
          ariaSelected: this.fleetTab === id,
          class: `ops-tab${this.fleetTab === id ? " is-active" : ""}`,
          onClick: () => this.switchFleetTab(id),
        },
        label,
      );
    this.fleetTabsBar.append(makeTab("nodes", "Nodes"), makeTab("updates", "Node Updates"));
  }

  private switchFleetTab(tab: "nodes" | "updates"): void {
    this.fleetTab = tab;
    this.renderFleetTabs();
    if (tab === "updates") {
      this.nodesPane.classList.add("hidden");
      this.updatesPane.classList.remove("hidden");
      this.updatesCleanup?.();
      this.updatesCleanup = renderUpdatesTab({
        ctx: this.ctx,
        host: this.updatesPane,
        actions: h("div", {}),
      });
    } else {
      this.updatesCleanup?.();
      this.updatesCleanup = null;
      this.updatesPane.classList.add("hidden");
      this.nodesPane.classList.remove("hidden");
    }
  }

  destroy(): void {
    this.destroyed = true;
    this.createdToken = null;
    this.updatesCleanup?.();
    this.updatesCleanup = null;
    if (this.refreshTimer !== null) {
      window.clearInterval(this.refreshTimer);
      this.refreshTimer = null;
    }
    for (const u of this.unsubs) u();
    this.unsubs = [];
  }

  private async load(forceRefresh = false): Promise<void> {
    if (this.items.length === 0) {
      this.loading = true;
      this.renderTable();
    }
    this.forbidden = false;
    this.errorMsg = null;
    try {
      const [sumRes, aprRes, tokRes] = await Promise.all([
        fetchFleetSummaries(this.ctx.api, forceRefresh),
        listApprovals(this.ctx.api).catch(() => []),
        this.ctx.store.isAdmin() ? listPendingEnrollmentTokens(this.ctx.api).catch(() => []) : Promise.resolve([]),
      ]);
      if (this.destroyed) return;
      this.items = sumRes.items ?? [];
      this.latestVersion = sumRes.latestVersion ?? null;
      this.pendingApprovalsCount = aprRes.filter((a) => a.status === "pending").length;
      this.pendingTokens = tokRes;

      if (this.waitingForLabel) {
        const matched = this.items.find((n) => n.label === this.waitingForLabel && n.online);
        if (matched) {
          this.connectedNodeName = matched.label;
          this.waitingForLabel = null;
          this.createdToken = null;
          this.selectedNodeId = matched.nodeId;
          this.renderTokenBox();
        }
      }

      if (!this.selectedNodeId || !this.items.some((n) => n.nodeId === this.selectedNodeId)) {
        const firstOnline = this.items.find((n) => n.online) ?? this.items[0];
        if (firstOnline) this.selectedNodeId = firstOnline.nodeId;
      }
      this.loading = false;
      this.renderHeader();
      this.renderPendingTokens();
      this.renderTable();
      if (this.selectedNodeId && (forceRefresh || this.selectedReport?.nodeId !== this.selectedNodeId)) {
        void this.loadNodeDetail(this.selectedNodeId, false);
      }
    } catch (err) {
      if (this.destroyed) return;
      this.loading = false;
      if (err instanceof ApiError && err.status === 403) {
        this.forbidden = true;
      } else {
        this.errorMsg = err instanceof Error ? err.message : "Failed to load fleet";
      }
      this.renderHeader();
      this.renderTable();
    }
  }

  private async loadNodeDetail(nodeId: string, refresh: boolean): Promise<void> {
    this.statusLoading = true;
    this.renderDetail();
    try {
      const [rep, aud] = await Promise.all([
        fetchNodeStatus(this.ctx.api, nodeId, refresh).catch(() => null),
        listOpsAudit(this.ctx.api, { nodeId }).catch(() => [] as OpsAuditRecord[]),
      ]);
      if (this.destroyed || this.selectedNodeId !== nodeId) return;
      this.selectedReport = rep;
      this.selectedAudit = aud.slice(0, 20);
      this.statusLoading = false;
      this.renderDetail();
    } catch {
      if (this.destroyed || this.selectedNodeId !== nodeId) return;
      this.statusLoading = false;
      this.renderDetail();
    }
  }

  private async handleCreateToken(): Promise<void> {
    const label = this.labelInput.value.trim();
    if (!label) {
      this.ctx.toast.error("Enter a node label first");
      return;
    }
    try {
      const created = await createEnrollmentToken(this.ctx.api, label);
      this.createdToken = created;
      this.waitingForLabel = created.label;
      this.connectedNodeName = null;
      this.labelInput.value = "";
      this.renderTokenBox();
      this.ctx.toast.success(`Enrollment token created for ${created.label}`);
      void this.load(false);
    } catch (err) {
      this.ctx.toast.error(err instanceof Error ? err.message : "Token creation failed");
    }
  }

  private renderTokenBox(): void {
    clear(this.tokenBox);
    if (this.connectedNodeName) {
      this.tokenBox.className = "ops-banner ops-banner--ok";
      this.tokenBox.append(
        h("strong", {}, `Connected: ${this.connectedNodeName} enrolled and online.`),
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            style: "margin-left:auto",
            onClick: () => {
              this.connectedNodeName = null;
              this.renderTokenBox();
            },
          },
          "Dismiss",
        ),
      );
      return;
    }
    const tok = this.createdToken;
    if (!tok) {
      this.tokenBox.className = "ops-banner ops-banner--ok hidden";
      return;
    }
    this.tokenBox.className = "ops-banner ops-banner--ok";
    const cmdResult = buildNodeInstallCommand({
      version: this.ctx.store.get().version || "",
      token: tok.token,
      hubFingerprint: tok.hubFingerprint,
      enableSelfUpdate: this.enableSelfUpdateOpt,
    });
    const copyBtn = h("button", { type: "button", class: "btn btn-sm" }, "Copy Token");
    copyBtn.addEventListener("click", () => {
      void navigator.clipboard?.writeText(tok.token).then(
        () => this.ctx.toast.success("Enrollment token copied"),
        () => this.ctx.toast.error("Copy failed"),
      );
    });
    const dismissBtn = h("button", { type: "button", class: "btn btn-sm" }, "Dismiss");
    dismissBtn.addEventListener("click", () => {
      this.createdToken = null;
      this.waitingForLabel = null;
      this.renderTokenBox();
    });
    const actions: HTMLElement[] = [copyBtn, dismissBtn];
    this.tokenBox.append(
      h(
        "strong",
        {},
        `Step 2: Run install on ${tok.label} (single-use token, expires in ${formatCountdown(tok.expiresAt)}): `,
      ),
      h("code", { class: "ops-code" }, tok.token),
    );
    if (tok.hubFingerprint) {
      this.tokenBox.append(
        h("div", { class: "ops-muted" }, "Hub key fingerprint: ", h("code", { class: "ops-code" }, tok.hubFingerprint)),
      );
    }
    if (cmdResult.kind === "release") {
      const copyCmdBtn = h(
        "button",
        { type: "button", class: "btn btn-sm btn-primary" },
        "Copy Install Command",
      );
      copyCmdBtn.addEventListener("click", () => {
        void navigator.clipboard?.writeText(cmdResult.command).then(
          () => this.ctx.toast.success("Install command copied"),
          () => this.ctx.toast.error("Copy failed"),
        );
      });
      actions.unshift(copyCmdBtn);
      this.tokenBox.append(
        h(
          "div",
          { class: "ops-muted" },
          `Ready-to-paste node install command (downloads & verifies v${cmdResult.version} checksum, passes token via stdin):`,
        ),
        h("pre", { class: "ops-code ops-install-cmd" }, cmdResult.command),
      );
    } else {
      this.tokenBox.append(
        h("div", { class: "ops-muted ops-install-unavailable" }, cmdResult.message),
      );
    }
    this.tokenBox.append(
      h("div", { class: "ops-muted ops-waiting-connect" }, `Step 3: Waiting for ${tok.label} to connect...`),
      h("div", { class: "ops-actions" }, ...actions),
    );
  }

  private renderPendingTokens(): void {
    clear(this.pendingTokensHost);
    if (this.pendingTokens.length === 0) return;
    const wrap = h("div", { class: "ops-card" }, h("div", { class: "ops-section-title" }, "Pending Unused Enrollment Tokens"));
    for (const pt of this.pendingTokens) {
      wrap.append(
        h(
          "div",
          { class: "ops-item-top" },
          h("strong", {}, pt.label),
          h("span", { class: "ops-muted" }, `expires in ${formatCountdown(pt.expiresAt)}`),
          h(
            "button",
            {
              type: "button",
              class: "btn btn-sm btn-danger",
              style: "margin-left:auto",
              onClick: async () => {
                try {
                  await revokePendingEnrollmentToken(this.ctx.api, pt.id);
                  this.ctx.toast.success(`Revoked token for ${pt.label}`);
                  void this.load(false);
                } catch (err) {
                  this.ctx.toast.error(err instanceof Error ? err.message : "Revoke failed");
                }
              },
            },
            "Revoke",
          ),
        ),
      );
    }
    this.pendingTokensHost.append(wrap);
  }

  private renderDialogs(): void {
    clear(this.dialogHost);
    if (this.confirmRevokeNode) {
      const target = this.confirmRevokeNode;
      const box = h(
        "div",
        { class: "ops-banner ops-banner--warn" },
        h(
          "div",
          {},
          h("strong", {}, `Confirm revoke node "${target.label}" (${target.nodeId})? `),
          "Revoking this node disconnects it immediately and invalidates its enrollment key. Re-enrolling requires generating a new token.",
        ),
        h(
          "div",
          { class: "ops-actions" },
          h(
            "button",
            {
              type: "button",
              class: "btn btn-sm btn-danger",
              onClick: async () => {
                try {
                  await revokeOpsNode(this.ctx.api, target.nodeId);
                  this.confirmRevokeNode = null;
                  this.renderDialogs();
                  this.ctx.toast.success(`Node ${target.label} revoked`);
                  void this.load(false);
                } catch (err) {
                  this.ctx.toast.error(err instanceof Error ? err.message : "Revoke failed");
                }
              },
            },
            "Confirm Revoke",
          ),
          h(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              onClick: () => {
                this.confirmRevokeNode = null;
                this.renderDialogs();
              },
            },
            "Cancel",
          ),
        ),
      );
      this.dialogHost.append(box);
    }
    if (this.renameNodeTarget) {
      const target = this.renameNodeTarget;
      const input = h("input", {
        type: "text",
        class: "ops-input",
        value: target.label,
        ariaLabel: `New label for ${target.label}`,
      }) as HTMLInputElement;
      const form = h(
        "form",
        { class: "ops-banner ops-banner--ok" },
        h("strong", {}, `Rename "${target.label}":`),
        input,
        h("button", { type: "submit", class: "btn btn-sm btn-primary" }, "Save"),
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: () => {
              this.renameNodeTarget = null;
              this.renderDialogs();
            },
          },
          "Cancel",
        ),
      );
      form.addEventListener("submit", async (e: Event) => {
        e.preventDefault();
        try {
          await renameOpsNode(this.ctx.api, target.nodeId, input.value);
          this.renameNodeTarget = null;
          this.renderDialogs();
          this.ctx.toast.success("Node renamed");
          void this.load(false);
        } catch (err) {
          this.ctx.toast.error(err instanceof Error ? err.message : "Rename failed");
        }
      });
      this.dialogHost.append(form);
    }
  }

  private renderHeader(): void {
    clear(this.headerHost);
    const counts = computeFleetCounts(this.items);
    const pill = (label: string, filter: FleetFilter, cls = "") =>
      h(
        "button",
        {
          type: "button",
          class: `ops-pill ops-fleet-count-btn ${cls} ${this.filter === filter ? "is-active" : ""}`.trim(),
          onClick: () => {
            this.filter = this.filter === filter ? "all" : filter;
            this.renderHeader();
            this.renderTable();
          },
        },
        label,
      );

    this.headerHost.append(
      pill(`${this.items.length} all`, "all"),
      pill(`${counts.online} online`, "online", "ops-pill--ok"),
      pill(`${counts.offline} offline`, "offline", counts.offline > 0 ? "ops-pill--warn" : ""),
      pill(`${counts.stale} stale`, "stale", counts.stale > 0 ? "ops-pill--warn" : ""),
      pill(
        this.latestVersion === null && counts.outdated === 0
          ? "latest unknown"
          : `${counts.outdated} outdated`,
        "outdated",
        counts.outdated > 0 ? "ops-pill--warn" : "",
      ),
      pill(`${counts.failed} failed services`, "failed", counts.failed > 0 ? "ops-pill--error" : ""),
      h(
        "button",
        {
          type: "button",
          class: `ops-pill ops-fleet-count-btn ${this.pendingApprovalsCount > 0 ? "ops-pill--warn" : ""}`.trim(),
          onClick: () => this.openApp("approvals"),
        },
        `${this.pendingApprovalsCount} pending approvals`,
      ),
    );
  }

  private toggleSort(field: FleetSortField): void {
    if (this.sortBy === field) {
      this.sortDir = this.sortDir === "asc" ? "desc" : "asc";
    } else {
      this.sortBy = field;
      this.sortDir = "asc";
    }
    this.renderTable();
  }

  private renderTable(): void {
    clear(this.tableHost);
    if (this.loading && this.items.length === 0) {
      this.tableHost.append(
        h("div", { class: "ops-card ops-skeleton" }, h("div", { class: "ops-muted" }, "Loading fleet nodes...")),
      );
      return;
    }
    if (this.forbidden) {
      this.tableHost.append(
        h("div", { class: "ops-banner ops-banner--warn" }, "Permission required to view fleet nodes."),
      );
      return;
    }
    if (this.errorMsg && this.items.length === 0) {
      this.tableHost.append(
        h(
          "div",
          { class: "ops-banner ops-banner--error" },
          h("span", {}, this.errorMsg),
          h("button", { type: "button", class: "btn btn-sm", onClick: () => void this.load(true) }, "Retry"),
        ),
      );
      return;
    }

    if (this.items.length === 1 && this.items[0]?.isLocal) {
      this.tableHost.append(
        h(
          "div",
          { class: "ops-banner ops-banner--ok" },
          "Your fleet currently has only the local server node. Enter a label above and click Create Enrollment Token to add another Linux server.",
        ),
      );
    }

    const visible = filterAndSortFleet(this.items, {
      filter: this.filter,
      search: this.search,
      sortBy: this.sortBy,
      sortDir: this.sortDir,
    });
    if (visible.length === 0) {
      this.tableHost.append(h("div", { class: "ops-empty" }, "No matching nodes."));
      return;
    }

    const sortTh = (label: string, field: FleetSortField) => {
      const marker = this.sortBy === field ? (this.sortDir === "asc" ? " ▲" : " ▼") : "";
      return h(
        "th",
        {},
        h(
          "button",
          {
            type: "button",
            class: "ops-sort-btn",
            onClick: () => this.toggleSort(field),
          },
          `${label}${marker}`,
        ),
      );
    };

    const table = h("table", { class: "ops-table ops-fleet-table" });
    table.append(
      h(
        "thead",
        {},
        h(
          "tr",
          {},
          sortTh("Status", "status"),
          sortTh("Label", "label"),
          sortTh("Agent", "agentVersion"),
          sortTh("OS / Kernel", "os"),
          sortTh("CPU", "cpu"),
          sortTh("Memory", "memory"),
          sortTh("Disk", "disk"),
          sortTh("Failed", "failed"),
          sortTh("Uptime", "uptime"),
          sortTh("Last Seen", "lastSeen"),
          h("th", {}, "Actions"),
        ),
      ),
    );

    const tbody = h("tbody", {});
    const isAdmin = this.ctx.store.isAdmin();

    for (const n of visible) {
      const isSelected = n.nodeId === this.selectedNodeId;
      const isDimmed = n.status !== "online";
      const statusReason =
        n.status === "online"
          ? "Connected and reporting"
          : n.status === "stale"
            ? "Connected but heartbeat is stale"
            : "Disconnected (showing last known values)";

      const versionCell = h("td", {}, n.agentVersion || "not reported");
      if (n.updateAvailable) {
        versionCell.append(
          " ",
          h(
            "button",
            {
              type: "button",
              class: "ops-badge ops-badge-warn ops-update-link-badge",
              onClick: (e: Event) => {
                e.stopPropagation();
                this.openApp("fleet", { tab: "updates" });
              },
            },
            `update available (${n.latestVersion ?? "new"})`,
          ),
        );
      }

      const memPct = n.memUsedPercent;
      const memCell = h(
        "td",
        {},
        memPct !== null
          ? h(
              "div",
              { class: "ops-bar-wrap" },
              h("span", {}, formatPercent(memPct)),
              h("div", { class: "ops-bar" }, h("div", { class: "ops-bar-fill", style: `width:${Math.min(100, memPct)}%` })),
            )
          : h("span", { class: "ops-muted" }, "not reported by this agent version"),
      );

      const diskText = fullestMountLabel(n);
      const diskPct = n.maxDiskPercent;
      const diskCell = h(
        "td",
        {},
        diskPct !== null
          ? h(
              "div",
              { class: "ops-bar-wrap" },
              h("span", {}, diskText),
              h("div", { class: "ops-bar" }, h("div", { class: "ops-bar-fill", style: `width:${Math.min(100, diskPct)}%` })),
            )
          : h("span", { class: "ops-muted" }, "not reported by this agent version"),
      );

      const failCount = n.failedServiceCount;
      const failCell = h(
        "td",
        {},
        failCount === null
          ? h("span", { class: "ops-muted" }, "not reported")
          : h(
              "span",
              { class: failCount > 0 ? "ops-badge ops-badge-error" : "ops-muted" },
              String(failCount),
            ),
      );

      const actionsCell = h(
        "td",
        { class: "ops-actions" },
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: (e: Event) => {
              e.stopPropagation();
              this.openApp("agent", { nodeId: n.nodeId });
            },
          },
          "Ops Agent",
        ),
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: (e: Event) => {
              e.stopPropagation();
              this.openApp("monitor", { nodeId: n.nodeId });
            },
          },
          "Monitor",
        ),
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: (e: Event) => {
              e.stopPropagation();
              this.openApp("controlpanel", { section: "updates" });
            },
          },
          "Updates",
        ),
        h(
          "button",
          {
            type: "button",
            class: "btn btn-sm",
            onClick: (e: Event) => {
              e.stopPropagation();
              void navigator.clipboard?.writeText(n.nodeId).then(
                () => this.ctx.toast.success("Node ID copied"),
                () => this.ctx.toast.error("Copy failed"),
              );
            },
          },
          "Copy ID",
        ),
        ...(isAdmin
          ? [
              h(
                "button",
                {
                  type: "button",
                  class: "btn btn-sm",
                  onClick: (e: Event) => {
                    e.stopPropagation();
                    this.renameNodeTarget = n;
                    this.renderDialogs();
                  },
                },
                "Rename",
              ),
              h(
                "button",
                {
                  type: "button",
                  class: "btn btn-sm btn-danger",
                  onClick: (e: Event) => {
                    e.stopPropagation();
                    this.confirmRevokeNode = n;
                    this.renderDialogs();
                  },
                },
                "Revoke",
              ),
            ]
          : []),
      );

      const tr = h(
        "tr",
        {
          class: `ops-row ${isSelected ? "is-active" : ""} ${isDimmed ? "is-dimmed" : ""}`.trim(),
          tabIndex: 0,
          onClick: () => {
            this.selectedNodeId = n.nodeId;
            this.renderTable();
            void this.loadNodeDetail(n.nodeId, false);
          },
        },
        h(
          "td",
          { title: statusReason },
          h("span", { class: `ops-status-dot is-${n.status}` }),
          ` ${n.status}`,
        ),
        h("td", {}, h("strong", {}, n.label), n.isLocal ? h("span", { class: "ops-pill" }, " local") : ""),
        versionCell,
        h("td", {}, [n.osShort, n.kernelShort].filter(Boolean).join(" / ") || "not reported by this agent version"),
        h("td", {}, formatAbsentMetric(n.cpuPercent, (v) => formatPercent(v))),
        memCell,
        diskCell,
        failCell,
        h("td", {}, formatAbsentMetric(n.uptimeSecs, (v) => formatDuration(v))),
        h("td", {}, n.lastSeenAt ? relativeTime(n.lastSeenAt) : "never"),
        actionsCell,
      );
      tbody.append(tr);
    }

    table.append(tbody);
    this.tableHost.append(h("div", { class: "ops-table-wrap", tabIndex: -1 }, table));
  }

  private renderDetail(): void {
    clear(this.detailHost);
    const node = this.items.find((n) => n.nodeId === this.selectedNodeId);
    if (!node) return;

    const tabs: Array<[DetailTab, string]> = [
      ["overview", "Overview"],
      ["resources", "Resources"],
      ["services", "Services"],
      ["activity", "Activity"],
      ["policy", "Policy"],
    ];
    const tabBar = h(
      "div",
      { class: "ops-tabs", role: "tablist" },
      ...tabs.map(([id, label]) =>
        h(
          "button",
          {
            type: "button",
            role: "tab",
            class: `btn btn-sm${this.detailTab === id ? " btn-primary" : ""}`,
            onClick: () => {
              this.detailTab = id;
              this.renderDetail();
            },
          },
          label,
        ),
      ),
    );
    this.detailHost.append(
      h(
        "div",
        { class: "ops-run-header" },
        h("strong", {}, `${node.label} (${node.nodeId})`),
        tabBar,
      ),
    );

    if (node.status !== "online") {
      const age = node.lastSeenAt ? relativeTime(node.lastSeenAt) : "unknown age";
      this.detailHost.append(
        h("div", { class: "ops-banner ops-banner--warn" }, `Node is ${node.status}. Last known values shown (stale: ${age}).`),
      );
    }

    if (this.detailTab === "overview") {
      this.detailHost.append(
        h(
          "div",
          { class: "ops-cards" },
          h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "OS & Kernel"), h("strong", {}, [node.osShort, node.kernelShort].filter(Boolean).join(" | ") || "not reported by this agent version")),
          h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Architecture & Cores"), h("strong", {}, `${node.arch || "not reported by this agent version"} | ${node.cores !== null ? `${node.cores} cores` : "not reported by this agent version"}`)),
          h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Agent Version"), h("strong", {}, node.agentVersion || "not reported by this agent version")),
          h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Uptime"), h("strong", {}, formatAbsentMetric(node.uptimeSecs, (v) => formatDuration(v)))),
          h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Enrolled / Last Seen"), h("strong", {}, `${formatDateTime(node.enrolledAt)} | ${node.lastSeenAt ? relativeTime(node.lastSeenAt) : "never"}`)),
          h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Pinned Hub Key Fingerprint"), h("code", { class: "ops-code" }, node.hubFingerprint || "not reported")),
        ),
      );
      return;
    }

    if (this.detailTab === "resources") {
      const cards = h(
        "div",
        { class: "ops-cards" },
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "CPU"), h("strong", {}, formatAbsentMetric(node.cpuPercent, (v) => formatPercent(v)))),
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Load (1m / 5m / 15m)"), h("strong", {}, node.load1 !== null ? `${node.load1.toFixed(2)} / ${node.load5?.toFixed(2) ?? "-"} / ${node.load15?.toFixed(2) ?? "-"}` : "not reported by this agent version")),
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Memory"), h("strong", {}, node.memUsedBytes !== null && node.memTotalBytes !== null ? `${formatBytes(node.memUsedBytes)} / ${formatBytes(node.memTotalBytes)} (${formatPercent(node.memUsedPercent ?? 0)})` : "not reported by this agent version")),
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Swap"), h("strong", {}, node.swapUsedBytes !== null && node.swapTotalBytes !== null ? `${formatBytes(node.swapUsedBytes)} / ${formatBytes(node.swapTotalBytes)}` : "not reported by this agent version")),
      );
      this.detailHost.append(cards);
      if (!node.mounts || node.mounts.length === 0) {
        this.detailHost.append(h("div", { class: "ops-empty" }, "Mounts: not reported by this agent version"));
      } else {
        const mWrap = h("div", { class: "ops-card" }, h("div", { class: "ops-section-title" }, "Mounts"));
        for (const m of node.mounts) {
          const pct = m.usedPercent ?? 0;
          mWrap.append(
            h(
              "div",
              { class: "ops-bar-wrap" },
              h("span", {}, `${m.mount}: ${m.usedPercent !== null ? `${pct.toFixed(0)}%` : "not reported"}`),
              h("div", { class: "ops-bar" }, h("div", { class: "ops-bar-fill", style: `width:${Math.min(100, pct)}%` })),
            ),
          );
        }
        this.detailHost.append(mWrap);
      }
      return;
    }

    if (this.detailTab === "services") {
      if (this.statusLoading && !this.selectedReport) {
        this.detailHost.append(h("div", { class: "ops-empty" }, "Loading services..."));
        return;
      }
      if (this.selectedReport) {
        this.detailHost.append(
          renderNodeStatusPanel(this.selectedReport, () => {
            if (this.selectedNodeId) void this.loadNodeDetail(this.selectedNodeId, true);
          }),
        );
      } else {
        this.detailHost.append(h("div", { class: "ops-empty" }, "Services: not reported by this agent version"));
      }
      return;
    }

    if (this.detailTab === "activity") {
      if (this.selectedAudit.length === 0) {
        this.detailHost.append(h("div", { class: "ops-empty" }, "No recent activity for this node."));
        return;
      }
      const list = h("div", { class: "ops-cards" });
      for (const a of this.selectedAudit) {
        list.append(
          h(
            "div",
            { class: "ops-card" },
            h("div", { class: "ops-item-top" }, h("strong", {}, a.eventType), h("span", { class: "ops-pill" }, a.status), h("span", { class: "ops-muted", style: "margin-left:auto" }, relativeTime(a.ts))),
            h("div", { class: "ops-muted" }, a.summary),
          ),
        );
      }
      this.detailHost.append(list);
      return;
    }

    // policy tab
    this.detailHost.append(
      h(
        "div",
        { class: "ops-cards" },
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Self-update (allow_self_update)"), h("strong", {}, node.allowSelfUpdate === null ? "not reported by this agent version" : node.allowSelfUpdate ? "enabled" : "disabled")),
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Mutating tools"), h("strong", {}, node.mutateEnabled === null ? "not reported by this agent version" : node.mutateEnabled ? "enabled" : "read-only")),
        h("div", { class: "ops-card" }, h("div", { class: "ops-meta" }, "Allowed tools count"), h("strong", {}, formatAbsentMetric(node.allowedToolsCount, (v) => String(v)))),
      ),
    );
  }
}

export const fleetApp: AppDefinition = {
  id: "fleet",
  name: "Fleet",
  icon: "server",
  description: "Manage enrolled nodes, resource health, policies, and enrollment tokens",
  singleton: true,
  defaultSize: { w: 980, h: 660 },
  minSize: { w: 480, h: 360 },
  mount(ctx: AppContext) {
    const view = new FleetView(ctx);
    view.mount();
    return { destroy: () => view.destroy() };
  },
};
