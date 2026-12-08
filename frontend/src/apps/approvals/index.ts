// Approvals window (C2): pending queue, readable args, risk level, live countdown,
// action_hash prefix, approve/deny, high-risk password re-auth dialog, and history.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { getScope, subscribeScope } from "../../core/scope";
import { createApprovalCard } from "../ops/approval-card";
import {
  decideApproval,
  listApprovals,
  shortHash,
  type OpsApproval,
} from "../ops/api";
import { enableApprovalPushAlerts } from "../ops/push";
import { pageHeader, statusPill } from "../../ui/primitives";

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
  private nodeSelectEl!: HTMLSelectElement;
  private nodeFilter = "";
  private localOverride = false;
  private reauthEl!: HTMLElement;

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-approvals-app");

    const toolbar = h("div", { class: "ops-toolbar" });
    this.tabsEl = h("div", { class: "ops-tabs", role: "tablist" });
    this.nodeSelectEl = h("select", {
      class: "ops-select ops-approvals-node-filter",
      ariaLabel: "Filter approvals by node",
    }) as HTMLSelectElement;
    const initScope = getScope();
    const pInit = this.ctx.params as Record<string, unknown> | undefined;
    if (typeof pInit?.nodeId === "string" && pInit.nodeId) {
      this.nodeFilter = pInit.nodeId;
      this.localOverride = true;
    } else if (initScope.kind === "node") {
      this.nodeFilter = initScope.nodeId;
    }
    this.nodeSelectEl.addEventListener("change", () => {
      this.nodeFilter = this.nodeSelectEl.value;
      this.localOverride = true;
      this.renderList();
    });
    const refreshBtn = h("button", { class: "btn btn-sm", type: "button" }, "Refresh");
    refreshBtn.addEventListener("click", () => void this.load());
    const pushBtn = h("button", { class: "btn btn-sm", type: "button" }, "Enable Push Alerts");
    pushBtn.addEventListener("click", () => {
      void enableApprovalPushAlerts(this.ctx.api).then(
        (msg) => this.ctx.toast.success(msg),
        (err) => this.ctx.toast.error(err instanceof Error ? err.message : "Push setup failed"),
      );
    });
    toolbar.append(this.tabsEl, this.nodeSelectEl, pushBtn, refreshBtn);

    this.reauthEl = h("div", { class: "ops-reauth-panel hidden" });
    this.listEl = h("div", { class: "ops-cards" });

    const header = pageHeader({
      title: "Approvals",
      badge: statusPill({ status: "neutral", label: "Human Gate" }),
      subtitle: "Mutating Ops Agent actions require explicit admin approval before execution.",
    });
    root.append(header, toolbar, this.reauthEl, this.listEl);

    this.unsub.push(
      this.ctx.events.on("ops.approval", () => void this.load()),
      this.ctx.events.on("ops.run", () => void this.load()),
      subscribeScope((s) => {
        if (this.localOverride) return;
        this.nodeFilter = s.kind === "node" ? s.nodeId : "";
        this.renderNodeFilter();
        this.renderList();
      }),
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
      this.renderNodeFilter();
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

  private renderNodeFilter(): void {
    const nodeMap = new Map<string, string>();
    for (const item of this.items) {
      nodeMap.set(item.nodeId, item.nodeLabel || item.nodeId);
    }
    if (this.nodeFilter && !nodeMap.has(this.nodeFilter)) {
      nodeMap.set(this.nodeFilter, this.nodeFilter);
    }
    this.nodeSelectEl.replaceChildren(
      h("option", { value: "" }, "All nodes (Fleet)"),
      ...Array.from(nodeMap.entries()).map(([id, label]) =>
        h("option", { value: id }, label === id ? id : `${label} (${id})`),
      ),
    );
    this.nodeSelectEl.value = this.nodeFilter;
  }

  private filteredItems(): OpsApproval[] {
    const byNode = this.nodeFilter
      ? this.items.filter((i) => i.nodeId === this.nodeFilter)
      : this.items;
    if (this.tab === "pending") return byNode.filter((i) => i.status === "pending");
    if (this.tab === "history") return byNode.filter((i) => i.status !== "pending");
    return byNode;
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
      this.listEl.append(
        createApprovalCard(item, {
          now,
          onApprove: () => this.submitDecision(item, "approve"),
          onReject: () => this.submitDecision(item, "deny", "Denied in UI"),
        }),
      );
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
