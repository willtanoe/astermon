// Approvals window (C2): pending queue, readable args, risk level, live countdown,
// action_hash prefix, approve/deny, high-risk password re-auth dialog, and history.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import {
  decideApproval,
  formatArgsSummary,
  formatCountdown,
  listApprovals,
  shortHash,
  type OpsApproval,
} from "../ops/api";
import { enableApprovalPushAlerts } from "../ops/push";

type FilterTab = "pending" | "history" | "all";

class ApprovalsView {
  private items: OpsApproval[] = [];
  private tab: FilterTab = "pending";
  private loading = true;
  private forbidden = false;
  private errorMsg: string | null = null;
  private reauthTarget: OpsApproval | null = null;
  private timer: number | null = null;
  private unsub: Array<() => void> = [];
  private destroyed = false;

  private listEl!: HTMLElement;
  private tabsEl!: HTMLElement;
  private reauthEl!: HTMLElement;

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-approvals-app");

    const toolbar = h("div", { class: "ops-toolbar" });
    this.tabsEl = h("div", { class: "ops-tabs", role: "tablist" });
    const refreshBtn = h("button", { class: "btn btn-sm", type: "button" }, "Refresh");
    refreshBtn.addEventListener("click", () => void this.load());
    const pushBtn = h("button", { class: "btn btn-sm", type: "button" }, "Enable Push Alerts");
    pushBtn.addEventListener("click", () => {
      void enableApprovalPushAlerts(this.ctx.api).then(
        (msg) => this.ctx.toast.success(msg),
        (err) => this.ctx.toast.error(err instanceof Error ? err.message : "Push setup failed"),
      );
    });
    toolbar.append(this.tabsEl, pushBtn, refreshBtn);

    this.reauthEl = h("div", { class: "ops-reauth-panel hidden" });
    this.listEl = h("div", { class: "ops-cards" });

    root.append(toolbar, this.reauthEl, this.listEl);

    this.unsub.push(
      this.ctx.events.on("ops.approval", () => void this.load()),
      this.ctx.events.on("ops.run", () => void this.load()),
    );
    this.timer = window.setInterval(() => {
      if (this.items.some((i) => i.status === "pending")) {
        this.renderList();
      }
    }, 1000);

    this.renderTabs();
    void this.load();
  }

  destroy(): void {
    this.destroyed = true;
    if (this.timer !== null) window.clearInterval(this.timer);
    for (const u of this.unsub) u();
  }

  private async load(): Promise<void> {
    this.loading = true;
    this.forbidden = false;
    this.errorMsg = null;
    this.renderList();
    try {
      const items = await listApprovals(this.ctx.api);
      if (this.destroyed) return;
      this.items = items;
      this.loading = false;
      this.renderList();
    } catch (err) {
      if (this.destroyed) return;
      this.loading = false;
      if (err instanceof ApiError && err.status === 403) {
        this.forbidden = true;
      } else {
        this.errorMsg = err instanceof Error ? err.message : "Failed to load approvals";
      }
      this.renderList();
    }
  }

  private renderTabs(): void {
    clear(this.tabsEl);
    const defs: Array<[FilterTab, string]> = [
      ["pending", "Pending"],
      ["history", "Decided & Expired"],
      ["all", "All"],
    ];
    for (const [id, label] of defs) {
      const btn = h(
        "button",
        {
          type: "button",
          role: "tab",
          class: `btn btn-sm${this.tab === id ? " btn-primary" : ""}`,
        },
        label,
      );
      btn.addEventListener("click", () => {
        this.tab = id;
        this.renderTabs();
        this.renderList();
      });
      this.tabsEl.append(btn);
    }
  }

  private filteredItems(): OpsApproval[] {
    if (this.tab === "pending") return this.items.filter((i) => i.status === "pending");
    if (this.tab === "history") return this.items.filter((i) => i.status !== "pending");
    return this.items;
  }

  private renderReauth(): void {
    clear(this.reauthEl);
    const target = this.reauthTarget;
    if (!target) {
      this.reauthEl.classList.add("hidden");
      return;
    }
    this.reauthEl.classList.remove("hidden");

    const pwInput = h("input", {
      type: "password",
      class: "ops-input",
      placeholder: "Enter your account password to confirm high-risk approval",
      ariaLabel: "Re-authentication password",
    });
    const reasonInput = h("input", {
      type: "text",
      class: "ops-input",
      placeholder: "Optional approval note",
      ariaLabel: "Approval reason",
    });
    const confirmBtn = h("button", { type: "submit", class: "btn btn-primary btn-sm" }, "Confirm Approve");
    const cancelBtn = h("button", { type: "button", class: "btn btn-sm" }, "Cancel");
    cancelBtn.addEventListener("click", () => {
      this.reauthTarget = null;
      this.renderReauth();
    });

    const form = h(
      "form",
      { class: "ops-reauth-form" },
      h("strong", {}, `Re-authenticate for ${target.tool} on ${target.nodeId} (${shortHash(target.actionHash)})`),
      pwInput,
      reasonInput,
      h("div", { class: "ops-actions" }, confirmBtn, cancelBtn),
    );
    form.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      void this.submitDecision(target, "approve", reasonInput.value.trim(), pwInput.value);
    });
    this.reauthEl.append(form);
    pwInput.focus();
  }

  private async submitDecision(
    item: OpsApproval,
    decision: "approve" | "deny",
    reason?: string,
    password?: string,
  ): Promise<void> {
    try {
      await decideApproval(this.ctx.api, item.id, decision, reason, password);
      this.reauthTarget = null;
      this.renderReauth();
      this.ctx.toast.success(`Approval ${decision === "approve" ? "approved" : "denied"}`);
      await this.load();
    } catch (err) {
      if (decision === "approve" && err instanceof ApiError && err.status === 401 && !password) {
        this.reauthTarget = item;
        this.renderReauth();
        return;
      }
      this.ctx.toast.error(err instanceof Error ? err.message : "Decision failed");
    }
  }

  private renderList(): void {
    clear(this.listEl);
    if (this.loading) {
      this.listEl.append(h("div", { class: "ops-empty" }, "Loading approvals…"));
      return;
    }
    if (this.forbidden) {
      this.listEl.append(
        h("div", { class: "ops-banner ops-banner--warn" }, "Permission required: ops.approve is needed to review approvals."),
      );
      return;
    }
    if (this.errorMsg) {
      this.listEl.append(h("div", { class: "ops-banner ops-banner--error" }, this.errorMsg));
      return;
    }

    const visible = this.filteredItems();
    if (visible.length === 0) {
      this.listEl.append(h("div", { class: "ops-empty" }, "No matching approvals."));
      return;
    }

    const now = Date.now();
    for (const item of visible) {
      const countdown = item.status === "pending" ? formatCountdown(item.expiresAt, now) : item.status;
      const card = h(
        "article",
        { class: "ops-card" },
        h(
          "div",
          { class: "ops-card-head" },
          h("strong", {}, `${item.tool} on ${item.nodeId}`),
          h("span", { class: `ops-pill ops-pill--risk-${item.riskLevel}` }, `${item.riskLevel} risk`),
          h("span", { class: `ops-pill ops-pill--${item.status}` }, item.status),
        ),
        h(
          "div",
          { class: "ops-card-meta" },
          h("span", { class: "ops-muted" }, `Hash: ${shortHash(item.actionHash)}`),
          h("span", { class: "ops-muted" }, `Requested by: ${item.requestedByUsername ?? item.requestedBy}`),
          h("span", { class: "ops-muted" }, item.status === "pending" ? `Expires in ${countdown}` : formatDateTime(item.createdAt)),
        ),
        h("pre", { class: "ops-pre" }, formatArgsSummary(item.args)),
      );

      if (item.status === "pending" && item.expiresAt > now) {
        const approveBtn = h("button", { type: "button", class: "btn btn-primary btn-sm" }, "Approve");
        const denyBtn = h("button", { type: "button", class: "btn btn-danger btn-sm" }, "Deny");
        approveBtn.addEventListener("click", () => {
          void this.submitDecision(item, "approve");
        });
        denyBtn.addEventListener("click", () => {
          void this.submitDecision(item, "deny", "Denied in UI");
        });
        card.append(h("div", { class: "ops-actions" }, approveBtn, denyBtn));
      }
      this.listEl.append(card);
    }
  }
}

export const approvalsApp: AppDefinition = {
  id: "approvals",
  name: "Approvals",
  description: "Review, re-authenticate, and approve or deny mutating Ops Agent actions.",
  icon: "check",
  defaultSize: { w: 760, h: 540 },
  minSize: { w: 460, h: 360 },
  mount(ctx) {
    const view = new ApprovalsView(ctx);
    view.mount();
    return { destroy: () => view.destroy() };
  },
};
