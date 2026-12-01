// Fleet window (C3): enrolled nodes, single-use enrollment token creation/copy/expiry, and node revocation.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import {
  createEnrollmentToken,
  formatCountdown,
  listOpsNodes,
  revokeOpsNode,
  type CreatedEnrollmentToken,
  type OpsNode,
} from "../ops/api";

class FleetView {
  private nodes: OpsNode[] = [];
  private createdToken: CreatedEnrollmentToken | null = null;
  private confirmRevokeId: string | null = null;
  private loading = true;
  private forbidden = false;
  private errorMsg: string | null = null;
  private destroyed = false;

  private labelInput!: HTMLInputElement;
  private tokenBox!: HTMLElement;
  private listEl!: HTMLElement;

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
    refreshBtn.addEventListener("click", () => void this.load());

    form.append(this.labelInput, enrollBtn, refreshBtn);
    form.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      void this.handleCreateToken();
    });

    this.tokenBox = h("div", { class: "ops-banner ops-banner--ok hidden" });
    this.listEl = h("div", { class: "ops-cards" });

    root.append(form, this.tokenBox, this.listEl);
    void this.load();
  }

  destroy(): void {
    this.destroyed = true;
  }

  private async load(): Promise<void> {
    this.loading = true;
    this.forbidden = false;
    this.errorMsg = null;
    this.renderList();
    try {
      const nodes = await listOpsNodes(this.ctx.api);
      if (this.destroyed) return;
      this.nodes = nodes;
      this.loading = false;
      this.renderList();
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
    this.tokenBox.append(
      h("strong", {}, `Single-use token for ${tok.label} (expires in ${formatCountdown(tok.expiresAt)}): `),
      h("code", { class: "ops-code" }, tok.token),
      h("div", { class: "ops-actions" }, copyBtn, dismissBtn),
    );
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

    for (const node of this.nodes) {
      const stateLabel = node.status === "revoked" ? "revoked" : node.online ? "online" : "offline";
      const card = h(
        "article",
        { class: "ops-card" },
        h(
          "div",
          { class: "ops-card-head" },
          h("strong", {}, node.label),
          h("span", { class: "ops-muted" }, node.id),
          h("span", { class: `ops-pill ops-pill--${stateLabel}` }, stateLabel),
        ),
        h(
          "div",
          { class: "ops-card-meta" },
          h("span", { class: "ops-muted" }, `Agent: ${node.agentVersion || "—"}`),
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
