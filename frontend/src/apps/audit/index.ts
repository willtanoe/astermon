// Ops Audit window (C4): filterable hash-chained ledger table, detail drawer, and Verify Chain action.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import { getScope, subscribeScope } from "../../core/scope";
import {
  getAuditStatus,
  listOpsAudit,
  shortHash,
  verifyAuditChain,
  type AuditVerifyResult,
  type OpsAuditRecord,
  type ScheduledAuditStatus,
} from "../ops/api";

class OpsAuditView {
  private items: OpsAuditRecord[] = [];
  private selected: OpsAuditRecord | null = null;
  private verifyRes: AuditVerifyResult | null = null;
  private scheduledStatus: ScheduledAuditStatus | null = null;
  private loading = true;
  private forbidden = false;
  private errorMsg: string | null = null;
  private localOverride = false;
  private unsubScope: (() => void) | null = null;
  private destroyed = false;

  private nodeInput!: HTMLInputElement;
  private toolInput!: HTMLInputElement;
  private eventInput!: HTMLInputElement;
  private verifyBanner!: HTMLElement;
  private tableBody!: HTMLElement;
  private drawerEl!: HTMLElement;

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-audit-app");

    const filterForm = h("form", { class: "ops-toolbar" });
    this.nodeInput = h("input", {
      type: "text",
      class: "ops-input",
      placeholder: "Filter nodeId",
      ariaLabel: "Filter by node ID",
    });
    this.toolInput = h("input", {
      type: "text",
      class: "ops-input",
      placeholder: "Filter tool",
      ariaLabel: "Filter by tool",
    });
    this.eventInput = h("input", {
      type: "text",
      class: "ops-input",
      placeholder: "Filter eventType",
      ariaLabel: "Filter by event type",
    });
    const filterBtn = h("button", { type: "submit", class: "btn btn-sm" }, "Filter");
    const verifyBtn = h("button", { type: "button", class: "btn btn-primary btn-sm" }, "Verify Chain");
    verifyBtn.addEventListener("click", () => void this.handleVerify());

    filterForm.append(this.nodeInput, this.toolInput, this.eventInput, filterBtn, verifyBtn);
    filterForm.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      void this.load();
    });

    this.verifyBanner = h("div", { class: "ops-banner hidden" });

    const split = h("div", { class: "ops-split" });
    const tableWrap = h("div", { class: "ops-table-wrap", tabIndex: -1 });
    const table = h("table", { class: "ops-table" });
    const thead = h(
      "thead",
      {},
      h(
        "tr",
        {},
        h("th", {}, "#"),
        h("th", {}, "Time"),
        h("th", {}, "Event"),
        h("th", {}, "Node"),
        h("th", {}, "Tool"),
        h("th", {}, "Status"),
        h("th", {}, "Action Hash"),
      ),
    );
    this.tableBody = h("tbody", {});
    table.append(thead, this.tableBody);
    tableWrap.append(table);

    this.drawerEl = h("aside", { class: "ops-drawer", ariaLabel: "Audit record details" });
    split.append(tableWrap, this.drawerEl);

    root.append(filterForm, this.verifyBanner, split);
    const pInit = this.ctx.params as Record<string, unknown> | undefined;
    const paramNode = typeof pInit?.nodeId === "string" ? pInit.nodeId : "";
    if (paramNode) {
      this.nodeInput.value = paramNode;
      this.localOverride = true;
    } else {
      const s = getScope();
      if (s.kind === "node") this.nodeInput.value = s.nodeId;
    }
    filterForm.addEventListener("submit", () => {
      this.localOverride = true;
    });
    this.unsubScope = subscribeScope((s) => {
      if (this.localOverride) return;
      this.nodeInput.value = s.kind === "node" ? s.nodeId : "";
      void this.load();
    });
    void this.load();
    void this.loadScheduledStatus();
  }

  private async loadScheduledStatus(): Promise<void> {
    try {
      const st = await getAuditStatus(this.ctx.api);
      if (this.destroyed || !st) return;
      this.scheduledStatus = st;
      this.verifyRes = st.result;
      this.renderVerifyBanner();
    } catch {
      // ignore if not yet verified or forbidden
    }
  }

  destroy(): void {
    this.destroyed = true;
    this.unsubScope?.();
  }

  private async load(): Promise<void> {
    this.loading = true;
    this.forbidden = false;
    this.errorMsg = null;
    this.renderTable();
    try {
      const items = await listOpsAudit(this.ctx.api, {
        nodeId: this.nodeInput.value.trim() || undefined,
        tool: this.toolInput.value.trim() || undefined,
        eventType: this.eventInput.value.trim() || undefined,
      });
      if (this.destroyed) return;
      this.items = items;
      this.loading = false;
      this.renderTable();
      this.renderDrawer();
    } catch (err) {
      if (this.destroyed) return;
      this.loading = false;
      if (err instanceof ApiError && err.status === 403) {
        this.forbidden = true;
      } else {
        this.errorMsg = err instanceof Error ? err.message : "Failed to load audit log";
      }
      this.renderTable();
    }
  }

  private async handleVerify(): Promise<void> {
    try {
      const res = await verifyAuditChain(this.ctx.api);
      if (this.destroyed) return;
      this.verifyRes = res;
      this.renderVerifyBanner();
    } catch (err) {
      this.ctx.toast.error(err instanceof Error ? err.message : "Verify chain failed");
    }
  }

  private renderVerifyBanner(): void {
    const res = this.verifyRes;
    if (!res) {
      this.verifyBanner.className = "ops-banner hidden";
      return;
    }
    if (res.valid) {
      const age = this.scheduledStatus
        ? ` · last verified ${formatDateTime(this.scheduledStatus.lastVerifiedAt)}${this.scheduledStatus.anchorStale ? " (anchor stale)" : ""}`
        : "";
      this.verifyBanner.className = this.scheduledStatus?.anchorStale
        ? "ops-banner ops-banner--warn"
        : "ops-banner ops-banner--ok";
      this.verifyBanner.textContent = `Audit chain verified: ${res.checkedRows} row(s), head ${shortHash(res.latestHash, 16)}${age}.`;
    } else {
      this.verifyBanner.className = "ops-banner ops-banner--error";
      this.verifyBanner.textContent = `Audit chain BROKEN at seq ${res.firstBrokenSeq ?? "?"}: ${res.reason ?? "hash mismatch"}`;
    }
  }

  private renderTable(): void {
    clear(this.tableBody);
    if (this.loading) {
      this.tableBody.append(h("tr", {}, h("td", { colspan: 7 }, "Loading audit records…")));
      return;
    }
    if (this.forbidden) {
      this.tableBody.append(h("tr", {}, h("td", { colspan: 7 }, "Permission required: ops.audit.read needed.")));
      return;
    }
    if (this.errorMsg) {
      this.tableBody.append(h("tr", {}, h("td", { colspan: 7 }, this.errorMsg)));
      return;
    }
    if (this.items.length === 0) {
      this.tableBody.append(h("tr", {}, h("td", { colspan: 7 }, "No audit entries match the filter.")));
      return;
    }

    for (const item of this.items) {
      const tr = h(
        "tr",
        {
          class: `ops-row${this.selected?.seq === item.seq ? " is-active" : ""}`,
          tabIndex: 0,
        },
        h("td", {}, String(item.seq)),
        h("td", {}, formatDateTime(item.ts)),
        h("td", {}, item.eventType),
        h("td", {}, item.nodeId ?? "—"),
        h("td", {}, item.tool ?? "—"),
        h("td", {}, item.status),
        h("td", {}, shortHash(item.actionHash)),
      );
      const select = () => {
        this.selected = item;
        this.renderTable();
        this.renderDrawer();
      };
      tr.addEventListener("click", select);
      tr.addEventListener("keydown", (e: KeyboardEvent) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          select();
        }
      });
      this.tableBody.append(tr);
    }
  }

  private renderDrawer(): void {
    clear(this.drawerEl);
    if (!this.selected) {
      this.drawerEl.append(h("div", { class: "ops-empty" }, "Select an audit row to inspect details."));
      return;
    }
    const r = this.selected;
    this.drawerEl.append(
      h("div", { class: "ops-section-title" }, `Audit #${r.seq}`),
      h("div", { class: "ops-kv" }, h("strong", {}, "Event: "), r.eventType),
      h("div", { class: "ops-kv" }, h("strong", {}, "Status: "), r.status),
      h("div", { class: "ops-kv" }, h("strong", {}, "Node: "), r.nodeId ?? "—"),
      h("div", { class: "ops-kv" }, h("strong", {}, "Tool: "), r.tool ?? "—"),
      h("div", { class: "ops-kv" }, h("strong", {}, "Run: "), r.runId ?? "—"),
      h("div", { class: "ops-kv" }, h("strong", {}, "Approval: "), r.approvalId ?? "—"),
      h("div", { class: "ops-kv" }, h("strong", {}, "Prev Hash: "), shortHash(r.prevHash, 20)),
      h("div", { class: "ops-kv" }, h("strong", {}, "Hash: "), shortHash(r.hash, 20)),
      h("pre", { class: "ops-pre" }, r.summary),
    );
  }
}

export const auditApp: AppDefinition = {
  id: "audit",
  name: "Ops Audit",
  description: "Inspect and cryptographically verify the append-only Ops Agent audit chain.",
  icon: "list",
  defaultSize: { w: 920, h: 560 },
  minSize: { w: 540, h: 380 },
  mount(ctx) {
    const view = new OpsAuditView(ctx);
    view.mount();
    return { destroy: () => view.destroy() };
  },
};
