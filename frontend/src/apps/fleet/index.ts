// Fleet window (Part C): clickable header counts, sortable node table, row actions,
// tabbed node detail (Overview, Resources, Services, Activity, Policy), and step-by-step add-node flow.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatDuration, formatPercent, relativeTime } from "../../core/format";
import { formatAbsentMetric, getScope, subscribeScope } from "../../core/scope";
import {
  createEnrollmentToken,
  fetchFleetSummaries,
  formatCountdown,
  listApprovals,
  listPendingEnrollmentTokens,
  renameOpsNode,
  revokeOpsNode,
  revokePendingEnrollmentToken,
  type CreatedEnrollmentToken,
  type FleetNodeSummary,
  type PendingEnrollmentToken,
} from "../ops/api";
import {
  computeFleetCounts,
  filterAndSortFleet,
  type FleetFilter,
  type FleetSortField,
} from "./logic";
import {
  emptyState,
  noticeBanner,
  openDrawer,
  pageHeader,
  rowActionMenu,
  segmentedControl,
  skeletonBlock,
  tabsControl,
} from "../../ui/primitives";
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


class FleetView {
  private items: FleetNodeSummary[] = [];
  private latestVersion: string | null = null;
  private pendingApprovalsCount = 0;
  private pendingTokens: PendingEnrollmentToken[] = [];
  private selectedNodeId: string | null = null;
  private fleetTab: "nodes" | "updates" = "nodes";
  private updatesCleanup: (() => void) | null = null;
  private addDrawerForm!: HTMLFormElement;
  private drawerHandle: { close: () => void } | null = null;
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
  private dialogHost!: HTMLElement;
  private nodesPane!: HTMLElement;
  private updatesPane!: HTMLElement;
  private fleetTabsBar!: HTMLElement;
  private infoBannerHost!: HTMLElement;
  private infoBannerDismissed = false;
  private thresholds: { staleSecs: number; offlineSecs: number } | null = null;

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
    if (initFilter === "online" || initFilter === "attention" || initFilter === "offline" || initFilter === "stale" || initFilter === "outdated" || initFilter === "failed") {
      this.filter = initFilter;
    }
    const initNode = typeof pInit?.nodeId === "string" ? pInit.nodeId : "";
    if (initNode) {
      this.selectedNodeId = initNode;
    } else {
      const gs = getScope();
      if (gs.kind === "node") this.selectedNodeId = gs.nodeId;
    }

    const addNodeBtn = h(
      "button",
      {
        type: "button",
        class: "btn btn-sm btn-primary",
        onClick: () => this.openAddNodeDrawer(),
      },
      "+ Add Node",
    );

    const headerEl = pageHeader({
      title: "Fleet",
      subtitle: "Managed Linux servers enrolled with the Hub.",
      actions: [addNodeBtn],
    });

    this.infoBannerHost = h("div", { class: "ops-fleet-info-banner" });
    const infoBanner = this.renderInfoBanner();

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

    form.append(this.labelInput, selfUpdateLabel, enrollBtn);
    form.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      void this.handleCreateToken();
    });
    this.addDrawerForm = form as HTMLFormElement;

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
    this.fleetTabsBar = h("div", { class: "ops-fleet-tabs" });
    this.nodesPane = h(
      "div",
      {},
      infoBanner,
      this.dialogHost,
      this.headerHost,
      filterBar,
      this.tableHost,
    );
    this.updatesPane = h("div", { class: "ops-fleet-updates-pane hidden" });

    root.append(headerEl, this.fleetTabsBar, this.nodesPane, this.updatesPane);
    this.renderFleetTabs();
    this.renderHubBanner();

    const onShellRefresh = () => void this.load(false);
    window.addEventListener("astermon:refresh", onShellRefresh);
    this.unsubs.push(
      () => window.removeEventListener("astermon:refresh", onShellRefresh),
      this.ctx.events.on("ops.fleet", () => void this.load(false)),
      this.ctx.events.on("ops.node", () => void this.load(false)),
      this.ctx.events.on("ops.approval", () => void this.load(false)),
      this.ctx.events.on("ops.release", () => void this.load(false)),
      this.ctx.events.on("ops.attention", () => void this.load(false)),
      subscribeScope((gs) => {
        this.renderHubBanner();
        if (gs.kind === "node") {
          this.selectedNodeId = gs.nodeId;
          this.renderTable();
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
      }
      this.renderHeader();
      this.renderTable();
    });

    if (this.fleetTab === "updates") {
      this.switchFleetTab("updates");
    }
    this.renderHeader();
    this.renderTable();
    void this.load(false);
  }

  private openAddNodeDrawer(): void {
    this.drawerHandle?.close();
    this.drawerHandle = openDrawer({
      title: "Add Node",
      subtitle: "Create a single-use enrollment token and run the install command on your Linux server.",
      body: [this.addDrawerForm, this.tokenBox, this.pendingTokensHost],
      onClose: () => {
        this.drawerHandle = null;
      },
    });
  }

  private renderHubBanner(): void {
    // The Hub scope note is merged into the single info banner; the stacked
    // second banner has been removed.
  }

  private renderInfoBanner(): HTMLElement {
    clear(this.infoBannerHost);
    if (this.infoBannerDismissed) return this.infoBannerHost;
    // Threshold numbers come from the Attention API, never hardcoded here.
    const stale = this.thresholds?.staleSecs;
    const offline = this.thresholds?.offlineSecs;
    const timing =
      stale !== undefined && offline !== undefined
        ? ` Stale after ${stale}s, offline after ${offline}s.`
        : "";
    const banner = noticeBanner({
      kind: "info",
      message: `Nodes run astermon-node and send signed heartbeats.${timing} Select a row to open the node.`,
      action: h(
        "button",
        {
          type: "button",
          class: "btn btn-sm",
          ariaLabel: "Dismiss fleet info banner",
          onClick: () => {
            this.infoBannerDismissed = true;
            this.renderInfoBanner();
          },
        },
        "Dismiss",
      ),
    });
    this.infoBannerHost.append(banner);
    return this.infoBannerHost;
  }

  private renderFleetTabs(): void {
    clear(this.fleetTabsBar);
    this.fleetTabsBar.append(
      tabsControl({
        label: "Fleet sections",
        activeId: this.fleetTab,
        tabs: [
          { id: "nodes", label: "Nodes" },
          { id: "updates", label: "Node Updates" },
        ],
        onChange: (id) => this.switchFleetTab(id as "nodes" | "updates"),
      }),
      h(
        "p",
        { class: "ops-fleet-tab-desc muted small" },
        this.fleetTab === "updates"
          ? "Node Updates shows hub releases and the self-update roll-out status for enrolled nodes."
          : "",
      ),
    );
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
    this.drawerHandle?.close();
    this.drawerHandle = null;
    this.updatesCleanup?.();
    this.updatesCleanup = null;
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
      const [sumRes, aprRes, tokRes, attnRes] = await Promise.all([
        fetchFleetSummaries(this.ctx.api, forceRefresh),
        listApprovals(this.ctx.api).catch(() => []),
        this.ctx.store.isAdmin() ? listPendingEnrollmentTokens(this.ctx.api).catch(() => []) : Promise.resolve([]),
        this.ctx.api
          .get<{ thresholds?: { staleSecs?: number; offlineSecs?: number } }>("/api/ops/attention")
          .catch(() => null),
      ]);
      if (this.destroyed) return;
      this.items = sumRes.items ?? [];
      this.latestVersion = sumRes.latestVersion ?? null;
      this.pendingApprovalsCount = aprRes.filter((a) => a.status === "pending").length;
      this.pendingTokens = tokRes;
      if (attnRes?.thresholds?.staleSecs !== undefined && attnRes.thresholds.offlineSecs !== undefined) {
        this.thresholds = {
          staleSecs: attnRes.thresholds.staleSecs,
          offlineSecs: attnRes.thresholds.offlineSecs,
        };
      }

      if (this.waitingForLabel) {
        const matched = this.items.find((n) => n.label === this.waitingForLabel && n.online);
        if (matched) {
          this.connectedNodeName = matched.label;
          this.waitingForLabel = null;
          this.createdToken = null;
          this.renderTokenBox();
        }
      }

      this.loading = false;
      this.renderInfoBanner();
      this.renderHeader();
      this.renderPendingTokens();
      this.renderTable();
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
    void this.latestVersion;
    void this.pendingApprovalsCount;
    clear(this.headerHost);
    const counts = computeFleetCounts(this.items);
    const segValue: "all" | "online" | "attention" | "offline" =
      this.filter === "online" || this.filter === "attention" || this.filter === "offline"
        ? this.filter
        : "all";
    this.headerHost.append(
      segmentedControl({
        label: "Filter nodes by status",
        value: segValue,
        options: [
          { value: "all", label: "All", count: this.items.length },
          { value: "online", label: "Online", count: counts.online },
          { value: "attention", label: "Attention", count: counts.attention },
          { value: "offline", label: "Offline", count: counts.offline },
        ],
        onChange: (next) => {
          this.filter = next;
          this.renderHeader();
          this.renderTable();
        },
      }),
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
      this.tableHost.append(skeletonBlock(4));
      return;
    }
    if (this.forbidden) {
      this.tableHost.append(
        noticeBanner({ kind: "warning", message: "Permission required to view fleet nodes." }),
      );
      return;
    }
    if (this.errorMsg && this.items.length === 0) {
      this.tableHost.append(
        noticeBanner({
          kind: "danger",
          message: this.errorMsg,
          action: h("button", { type: "button", class: "btn btn-sm", onClick: () => void this.load(true) }, "Retry"),
        }),
      );
      return;
    }

    if (this.items.length === 1 && this.items[0]?.isLocal) {
      this.tableHost.append(
        noticeBanner({
          kind: "info",
          message: "Your fleet currently has only the local server node. Click + Add Node to enroll another Linux server.",
        }),
      );
    }

    const visible = filterAndSortFleet(this.items, {
      filter: this.filter,
      search: this.search,
      sortBy: this.sortBy,
      sortDir: this.sortDir,
    });
    if (visible.length === 0) {
      this.tableHost.append(emptyState({ title: "No matching nodes", detail: "Try clearing your search or status filter." }));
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
          : h("span", { class: "ops-muted", title: "No telemetry from this agent version" }, "Not reported"),
      );

      // Worst mount comes from the hub (single source of truth); fleet only
      // renders it.
      const diskPct = n.maxDiskPercent;
      const diskLabel = diskPct !== null ? `${diskPct}%${n.worstMount ? ` (${n.worstMount})` : ""}` : "";
      const diskCell = h(
        "td",
        { title: n.worstMount ? `Worst mount: ${n.worstMount}` : undefined },
        diskPct !== null
          ? h(
              "div",
              { class: "ops-bar-wrap" },
              h("span", {}, diskLabel),
              h("div", { class: "ops-bar" }, h("div", { class: "ops-bar-fill", style: `width:${Math.min(100, diskPct)}%` })),
            )
          : h("span", { class: "ops-muted", title: "No telemetry from this agent version" }, "Not reported"),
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
        {},
        rowActionMenu({
          label: `Actions for ${n.label}`,
          items: [
            {
              label: "Open Node Detail",
              onSelect: () => {
                window.location.hash = `#/nodes/${encodeURIComponent(n.nodeId)}`;
              },
            },
            {
              label: "Open Monitor",
              onSelect: () => this.openApp("monitor", { nodeId: n.nodeId }),
            },
            {
              label: "Ask Ops Agent",
              onSelect: () => this.openApp("agent", { nodeId: n.nodeId }),
            },
            {
              label: "Node Updates",
              onSelect: () => this.openApp("fleet", { tab: "updates" }),
            },
            {
              label: "Copy Node ID",
              onSelect: () => {
                void navigator.clipboard?.writeText(n.nodeId).then(
                  () => this.ctx.toast.success("Node ID copied"),
                  () => this.ctx.toast.error("Copy failed"),
                );
              },
            },
            ...(isAdmin
              ? [
                  {
                    label: "Rename",
                    onSelect: () => {
                      this.renameNodeTarget = n;
                      this.renderDialogs();
                    },
                  },
                  {
                    label: "Revoke",
                    danger: true,
                    onSelect: () => {
                      this.confirmRevokeNode = n;
                      this.renderDialogs();
                    },
                  },
                ]
              : []),
          ],
        }),
      );

      const osText = [n.osShort, n.kernelShort].filter(Boolean).join(" / ");
      const osCell = h(
        "td",
        { class: "ops-truncate", title: osText || "Not reported" },
        osText || "Not reported",
      );
      void versionCell;

      const tr = h(
        "tr",
        {
          class: `ops-row ui-clickable-row ${isSelected ? "is-active" : ""} ${isDimmed ? "is-dimmed" : ""}`.trim(),
          tabIndex: 0,
          onClick: () => {
            window.location.hash = `#/nodes/${encodeURIComponent(n.nodeId)}`;
          },
          onKeyDown: (e: KeyboardEvent) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              window.location.hash = `#/nodes/${encodeURIComponent(n.nodeId)}`;
            }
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
        osCell,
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
