// Fleet window (C3): enrolled nodes, single-use enrollment token creation/copy/expiry, and node revocation.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import {
  createEnrollmentToken,
  fetchFleetStatus,
  fetchNodeStatus,
  formatCountdown,
  getLatestNodeUpdate,
  listOpsNodes,
  requestNodeSelfUpdate,
  revokeOpsNode,
  type CreatedEnrollmentToken,
  type FleetSummaryRow,
  type LatestNodeUpdateResponse,
  type NodeStatusReport,
  type OpsNode,
} from "../ops/api";
import { formatOptionalMetric, renderNodeStatusPanel } from "./status";

export type NodeInstallCommandResult =
  | { kind: "release"; version: string; command: string }
  | { kind: "non_release"; reportedVersion: string; message: string };

export function buildNodeInstallCommand(opts: {
  version: string;
  hubUrl?: string;
  token?: string;
  hubFingerprint?: string;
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
  const rootHelper =
    `run_as_root() { if [ "$(id -u)" -eq 0 ]; then "$@"; elif command -v sudo >/dev/null 2>&1; then sudo "$@"; else echo "Root privileges or sudo are required to install astermon-node." >&2; return 1; fi; }`;
  const command =
    `( set -euo pipefail; arch=$(uname -m); ver="${rawVersion}"; pkg="astermon-node-\${ver}-linux-\${arch}.tar.gz"; base="https://github.com/willtanoe/astermon/releases/download/v\${ver}"; tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT; curl -fsSL "\${base}/\${pkg}" -o "$tmp/\${pkg}"; curl -fsSL "\${base}/SHA256SUMS" -o "$tmp/SHA256SUMS"; (cd "$tmp" && sha256sum --check --ignore-missing --strict SHA256SUMS); pkg_sha=$(awk -v p="$pkg" '$2==p {print $1}' "$tmp/SHA256SUMS"); tar -xzf "$tmp/\${pkg}" -C "$tmp" --strip-components=1 --wildcards "*/install-node.sh"; ${rootHelper}; ${tokenStep} | run_as_root bash "$tmp/install-node.sh" --hub-url "${resolvedHubUrl}"${fpArg} --tarball "$tmp/\${pkg}" --sha256 "$pkg_sha" --token-stdin )`;
  return { kind: "release", version: rawVersion, command };
}

export function isSemverNewer(candidate: string, current: string): boolean {
  const parse = (v: string): [number, number, number, number, number] | null => {
    const m = /^v?(\d+)\.(\d+)\.(\d+)(?:-rc(\d+))?$/.exec(v.trim());
    if (!m) return null;
    const rc = m[4] ? Number(m[4]) : 0;
    return [Number(m[1]), Number(m[2]), Number(m[3]), m[4] ? 0 : 1, rc];
  };
  const a = parse(candidate);
  const b = parse(current);
  if (!a || !b) return false;
  for (let i = 0; i < 5; i += 1) {
    const av = a[i] ?? 0;
    const bv = b[i] ?? 0;
    if (av !== bv) return av > bv;
  }
  return false;
}

class FleetView {
  private nodes: OpsNode[] = [];
  private summary: FleetSummaryRow[] = [];
  private updateInfo: LatestNodeUpdateResponse | null = null;
  private selectedNodeId: string | null = null;
  private selectedReport: NodeStatusReport | null = null;
  private statusLoading = false;
  private autoRefresh = true;
  private refreshTimer: number | null = null;
  private createdToken: CreatedEnrollmentToken | null = null;
  private confirmRevokeId: string | null = null;
  private loading = true;
  private forbidden = false;
  private errorMsg: string | null = null;
  private destroyed = false;

  private labelInput!: HTMLInputElement;
  private tokenBox!: HTMLElement;
  private summaryHost!: HTMLElement;
  private listEl!: HTMLElement;
  private statusHost!: HTMLElement;

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-fleet-app");

    const form = h("form", { class: "ops-toolbar" });
    this.labelInput = h("input", {
      type: "text",
      class: "ops-input",
      placeholder: "New node label (e.g. web-01)",
      ariaLabel: "New node label",
    });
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

    form.append(this.labelInput, enrollBtn, refreshBtn, autoLabel);
    form.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      void this.handleCreateToken();
    });

    this.tokenBox = h("div", { class: "ops-banner ops-banner--ok hidden" });
    this.summaryHost = h("div", { class: "ops-fleet-summary" });
    this.listEl = h("div", { class: "ops-cards" });
    this.statusHost = h("div", { class: "ops-fleet-status" });

    root.append(form, this.tokenBox, this.summaryHost, this.statusHost, this.listEl);
    this.refreshTimer = window.setInterval(() => {
      if (this.autoRefresh && !document.hidden) {
        void this.load(false);
      }
    }, 30_000);
    void this.load(false);
  }

  destroy(): void {
    this.destroyed = true;
    if (this.refreshTimer !== null) {
      window.clearInterval(this.refreshTimer);
      this.refreshTimer = null;
    }
  }

  private async load(forceRefresh = false): Promise<void> {
    this.loading = true;
    this.forbidden = false;
    this.errorMsg = null;
    this.renderList();
    try {
      const [nodes, summary, updateInfo] = await Promise.all([
        listOpsNodes(this.ctx.api),
        fetchFleetStatus(this.ctx.api, forceRefresh).catch(() => [] as FleetSummaryRow[]),
        getLatestNodeUpdate(this.ctx.api, forceRefresh).catch(() => null),
      ]);
      if (this.destroyed) return;
      this.nodes = nodes;
      this.summary = summary;
      this.updateInfo = updateInfo;
      if (!this.selectedNodeId) {
        const firstOnline = nodes.find((n) => n.online && n.status !== "revoked") ?? nodes[0];
        if (firstOnline) this.selectedNodeId = firstOnline.id;
      }
      this.loading = false;
      this.renderSummary();
      this.renderList();
      if (this.selectedNodeId) {
        void this.loadNodeStatus(this.selectedNodeId, forceRefresh);
      }
    } catch (err) {
      if (this.destroyed) return;
      this.loading = false;
      if (err instanceof ApiError && err.status === 403) {
        this.forbidden = true;
      } else {
        this.errorMsg = err instanceof Error ? err.message : "Failed to load fleet";
      }
      this.renderList();
    }
  }

  private async handleCreateToken(): Promise<void> {
    const label = this.labelInput.value.trim();
    if (!label) return;
    try {
      const created = await createEnrollmentToken(this.ctx.api, label);
      this.createdToken = created;
      this.labelInput.value = "";
      this.renderTokenBox();
      this.ctx.toast.success(`Enrollment token created for ${created.label}`);
    } catch (err) {
      this.ctx.toast.error(err instanceof Error ? err.message : "Failed to create enrollment token");
    }
  }

  private renderTokenBox(): void {
    clear(this.tokenBox);
    const tok = this.createdToken;
    if (!tok) {
      this.tokenBox.classList.add("hidden");
      return;
    }
    this.tokenBox.classList.remove("hidden");
    const cmdResult = buildNodeInstallCommand({
      version: this.ctx.store.get().version || "",
      token: tok.token,
      hubFingerprint: tok.hubFingerprint,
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
      this.renderTokenBox();
    });
    const actions: HTMLElement[] = [copyBtn, dismissBtn];
    this.tokenBox.append(
      h(
        "strong",
        {},
        `Single-use token for ${tok.label} (expires in ${formatCountdown(tok.expiresAt)}): `,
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
    this.tokenBox.append(h("div", { class: "ops-actions" }, ...actions));
  }

  private async handleRevoke(nodeId: string): Promise<void> {
    try {
      await revokeOpsNode(this.ctx.api, nodeId);
      this.confirmRevokeId = null;
      this.ctx.toast.success(`Node ${nodeId} revoked`);
      await this.load();
    } catch (err) {
      this.ctx.toast.error(err instanceof Error ? err.message : "Revoke failed");
    }
  }

  private renderList(): void {
    clear(this.listEl);
    if (this.loading) {
      this.listEl.append(h("div", { class: "ops-empty" }, "Loading fleet nodes…"));
      return;
    }
    if (this.forbidden) {
      this.listEl.append(
        h("div", { class: "ops-banner ops-banner--warn" }, "Permission required: ops.run or ops.nodes.manage needed."),
      );
      return;
    }
    if (this.errorMsg) {
      this.listEl.append(h("div", { class: "ops-banner ops-banner--error" }, this.errorMsg));
      return;
    }
    if (this.nodes.length === 0) {
      this.listEl.append(h("div", { class: "ops-empty" }, "No nodes enrolled yet."));
      return;
    }

    const latestVer = this.updateInfo?.release?.latestVersion ?? null;
    for (const node of this.nodes) {
      const stateLabel = node.status === "revoked" ? "revoked" : node.online ? "online" : "offline";
      const updateAvailable =
        node.status !== "revoked" &&
        Boolean(latestVer && node.agentVersion && isSemverNewer(latestVer, node.agentVersion));
      const card = h(
        "article",
        { class: "ops-card" },
        h(
          "div",
          { class: "ops-card-head" },
          h("strong", {}, node.label),
          node.isLocal ? h("span", { class: "ops-pill" }, "local") : null,
          h("span", { class: "ops-muted" }, node.id),
          h("span", { class: `ops-pill ops-pill--${stateLabel}` }, stateLabel),
          updateAvailable ? h("span", { class: "ops-pill ops-pill--warn" }, `Update available (${latestVer})`) : null,
        ),
        h(
          "div",
          { class: "ops-card-meta" },
          h("span", { class: "ops-muted" }, `Agent: ${node.agentVersion || "—"}`),
          h("span", { class: "ops-muted" }, `Latest (${this.updateInfo?.channel || "stable"}): ${latestVer || "—"}`),
          h("span", { class: "ops-muted" }, `Tools: ${node.supportedTools.length}`),
          h("span", { class: "ops-muted" }, `Last seen: ${node.lastSeenAt ? formatDateTime(node.lastSeenAt) : "never"}`),
        ),
      );

      if (node.status !== "revoked") {
        const actions = h("div", { class: "ops-actions" });
        if (this.confirmRevokeId === node.id) {
          const confirmBtn = h("button", { type: "button", class: "btn btn-danger btn-sm" }, "Confirm Revoke");
          const cancelBtn = h("button", { type: "button", class: "btn btn-sm" }, "Cancel");
          confirmBtn.addEventListener("click", () => void this.handleRevoke(node.id));
          cancelBtn.addEventListener("click", () => {
            this.confirmRevokeId = null;
            this.renderList();
          });
          actions.append(confirmBtn, cancelBtn);
        } else {
          const inspectBtn = h("button", { type: "button", class: "btn btn-sm btn-secondary" }, "Inspect");
          inspectBtn.addEventListener("click", () => {
            this.selectedNodeId = node.id;
            void this.loadNodeStatus(node.id, false);
          });
          actions.append(inspectBtn);
          if (updateAvailable && latestVer) {
            const updBtn = h("button", { type: "button", class: "btn btn-sm btn-primary" }, `Update to ${latestVer}`);
            updBtn.addEventListener("click", () => {
              void requestNodeSelfUpdate(this.ctx.api, node.id, latestVer).then(
                (res) => {
                  this.ctx.toast.success(`Update approval ${res.approvalId} created; approve in Approvals to apply`);
                },
                (err) => {
                  this.ctx.toast.error(err instanceof Error ? err.message : "Failed to request node update");
                },
              );
            });
            actions.append(updBtn);
          }
          const revBtn = h("button", { type: "button", class: "btn btn-danger btn-sm" }, "Revoke");
          revBtn.addEventListener("click", () => {
            this.confirmRevokeId = node.id;
            this.renderList();
          });
          actions.append(revBtn);
        }
        card.append(actions);
      }

      this.listEl.append(card);
    }
  }

  private async loadNodeStatus(nodeId: string, refresh: boolean): Promise<void> {
    this.statusLoading = true;
    this.renderStatusPanel();
    try {
      const report = await fetchNodeStatus(this.ctx.api, nodeId, refresh);
      if (this.destroyed || this.selectedNodeId !== nodeId) return;
      this.selectedReport = report;
    } catch {
      if (this.destroyed) return;
      this.selectedReport = null;
    } finally {
      this.statusLoading = false;
      this.renderStatusPanel();
    }
  }

  private renderSummary(): void {
    clear(this.summaryHost);
    if (this.summary.length === 0) return;
    const rows = this.summary.map((r) => {
      const svcText =
        r.servicesActive !== null
          ? `${r.servicesActive} ok${r.servicesFailed ? ` / ${r.servicesFailed} failed` : ""}`
          : "—";
      const tr = h(
        "tr",
        {
          style: "cursor:pointer",
          onClick: () => {
            this.selectedNodeId = r.nodeId;
            void this.loadNodeStatus(r.nodeId, false);
          },
        },
        h("td", {}, h("strong", {}, r.label)),
        h("td", {}, h("span", { class: `ops-badge ${r.online ? "ops-badge-ok" : "ops-badge-error"}` }, r.online ? "online" : "offline")),
        h("td", {}, formatOptionalMetric(r.load1, "", 2)),
        h("td", {}, formatOptionalMetric(r.memUsedPercent, "%")),
        h("td", {}, formatOptionalMetric(r.maxDiskPercent, "%", 0)),
        h("td", {}, svcText),
        h("td", { class: "ops-meta" }, r.lastSeenAt ? formatDateTime(r.lastSeenAt) : "never"),
      );
      return tr;
    });
    this.summaryHost.append(
      h("h4", { class: "ops-section-title" }, "Fleet Summary"),
      h(
        "table",
        { class: "ops-table" },
        h(
          "thead",
          {},
          h(
            "tr",
            {},
            h("th", {}, "Node"),
            h("th", {}, "Status"),
            h("th", {}, "Load 1m"),
            h("th", {}, "Memory"),
            h("th", {}, "Max Disk"),
            h("th", {}, "Services"),
            h("th", {}, "Last Seen"),
          ),
        ),
        h("tbody", {}, ...rows),
      ),
    );
  }

  private renderStatusPanel(): void {
    clear(this.statusHost);
    if (this.statusLoading && !this.selectedReport) {
      this.statusHost.append(h("div", { class: "ops-empty" }, "Loading node status…"));
      return;
    }
    if (this.selectedReport) {
      this.statusHost.append(
        renderNodeStatusPanel(this.selectedReport, () => {
          if (this.selectedNodeId) void this.loadNodeStatus(this.selectedNodeId, true);
        }),
      );
    }
  }
}

export const fleetApp: AppDefinition = {
  id: "fleet",
  name: "Fleet",
  description: "Manage enrolled nodes, create single-use enrollment tokens, and revoke compromised hosts.",
  icon: "server",
  defaultSize: { w: 760, h: 520 },
  minSize: { w: 460, h: 360 },
  mount(ctx) {
    const view = new FleetView(ctx);
    view.mount();
    return { destroy: () => view.destroy() };
  },
};
