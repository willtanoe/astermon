// Ops Audit window (C4): filterable hash-chained ledger table, detail drawer, and Verify Chain action.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import { getScope, subscribeScope } from "../../core/scope";
import {
  noticeBanner,
  pageHeader,
  statusPill,
} from "../../ui/primitives";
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
  private verifyError: string | null = null;
  private scheduledStatus: ScheduledAuditStatus | null = null;
  private allItems: OpsAuditRecord[] = [];
  private loading = true;
  private forbidden = false;
  private errorMsg: string | null = null;
  private localOverride = false;
  private unsubScope: (() => void) | null = null;
  private destroyed = false;

  private actorSelect!: HTMLSelectElement;
  private actionSelect!: HTMLSelectElement;
  private nodeSelect!: HTMLSelectElement;
  private rangeSelect!: HTMLSelectElement;
  private verifyBanner!: HTMLElement;
  private tableBody!: HTMLElement;
  private drawerEl!: HTMLElement;

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-audit-app");

    const verifyBtn = h("button", { type: "button", class: "btn btn-primary btn-sm" }, "Verify Chain");
    verifyBtn.addEventListener("click", () => void this.handleVerify());

    const header = pageHeader({
      title: "Audit Log",
      badge: statusPill({ status: "neutral", label: "Hash Chain" }),
      subtitle: "Tamper-evident ledger of control-plane and node actions.",
      actions: [verifyBtn],
    });

    const labeledSelect = (label: string, ariaLabel: string): { wrap: HTMLElement; select: HTMLSelectElement } => {
      const select = h("select", { class: "ops-select", ariaLabel }, h("option", { value: "" }, `All ${label.toLowerCase()}`)) as HTMLSelectElement;
      const wrap = h("label", { class: "ops-filter-field" }, h("span", { class: "small muted" }, label), select);
      return { wrap, select };
    };

    const actorF = labeledSelect("Actor", "Filter by actor");
    const actionF = labeledSelect("Action", "Filter by action");
    const nodeF = labeledSelect("Node", "Filter by node");
    this.actorSelect = actorF.select;
    this.actionSelect = actionF.select;
    this.nodeSelect = nodeF.select;

    this.rangeSelect = h(
      "select",
      { class: "ops-select", ariaLabel: "Filter by time range" },
      h("option", { value: "" }, "All time"),
      h("option", { value: "1h" }, "Last 1 hour"),
      h("option", { value: "24h" }, "Last 24 hours"),
      h("option", { value: "7d" }, "Last 7 days"),
    ) as HTMLSelectElement;
    const rangeWrap = h("label", { class: "ops-filter-field" }, h("span", { class: "small muted" }, "Time range"), this.rangeSelect);

    const filterForm = h("form", { class: "ops-toolbar" });
    const filterBtn = h("button", { type: "submit", class: "btn btn-sm" }, "Apply");

    filterForm.append(actorF.wrap, actionF.wrap, nodeF.wrap, rangeWrap, filterBtn);
    filterForm.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      this.localOverride = true;
      this.applyClientFiltersAndRender();
    });

    this.verifyBanner = h("div", {});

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

    root.append(header, filterForm, this.verifyBanner, split);
    const pInit = this.ctx.params as Record<string, unknown> | undefined;
    const paramNode = typeof pInit?.nodeId === "string" ? pInit.nodeId : "";
    if (paramNode) {
      this.nodeSelect.append(h("option", { value: paramNode }, paramNode));
      this.nodeSelect.value = paramNode;
      this.localOverride = true;
    } else {
      const s = getScope();
      if (s.kind === "node") {
        this.nodeSelect.append(h("option", { value: s.nodeId }, s.nodeId));
        this.nodeSelect.value = s.nodeId;
      }
    }
    this.unsubScope = subscribeScope((s) => {
      if (this.localOverride) return;
      this.nodeSelect.value = s.kind === "node" ? s.nodeId : "";
      this.applyClientFiltersAndRender();
    });
    this.renderVerifyBanner();
    void this.load();
    void this.loadScheduledStatus();
  }

  private async loadScheduledStatus(): Promise<void> {
    try {
      const st = await getAuditStatus(this.ctx.api);
      if (this.destroyed) return;
      if (!st) {
        this.verifyError = null;
        this.verifyRes = null;
      } else {
        this.scheduledStatus = st;
        this.verifyRes = st.result;
        this.verifyError = null;
      }
      this.renderVerifyBanner();
    } catch (err) {
      if (this.destroyed) return;
      this.verifyError = err instanceof Error ? err.message : "Could not load scheduled chain status";
      this.renderVerifyBanner();
    }
  }

  destroy(): void {
    this.destroyed = true;
    this.unsubScope?.();
  }

  private populateFilterOptions(): void {
    const fill = (sel: HTMLSelectElement, allLabel: string, vals: string[]) => {
      const prev = sel.value;
      const uniq = Array.from(new Set(vals.filter(Boolean))).sort();
      sel.replaceChildren(
        h("option", { value: "" }, allLabel),
        ...uniq.map((v) => h("option", { value: v }, v)),
      );
      if (prev && uniq.includes(prev)) sel.value = prev;
    };
    fill(
      this.actorSelect,
      "All actors",
      this.allItems.map((i) => (i.userId !== null ? `user:${i.userId}` : "system")),
    );
    fill(
      this.actionSelect,
      "All actions",
      this.allItems.map((i) => i.tool || i.eventType),
    );
    fill(
      this.nodeSelect,
      "All nodes",
      this.allItems.map((i) => i.nodeId ?? ""),
    );
  }

  private applyClientFiltersAndRender(): void {
    const actorVal = this.actorSelect.value;
    const actionVal = this.actionSelect.value;
    const nodeVal = this.nodeSelect.value;
    const rangeVal = this.rangeSelect.value;
    const now = Date.now();
    const cutoff =
      rangeVal === "1h"
        ? now - 3600_000
        : rangeVal === "24h"
          ? now - 86_400_000
          : rangeVal === "7d"
            ? now - 7 * 86_400_000
            : 0;

    this.items = this.allItems.filter((i) => {
      const actor = i.userId !== null ? `user:${i.userId}` : "system";
      const action = i.tool || i.eventType;
      if (actorVal && actor !== actorVal) return false;
      if (actionVal && action !== actionVal) return false;
      if (nodeVal && (i.nodeId ?? "") !== nodeVal) return false;
      if (cutoff > 0 && i.ts < cutoff) return false;
      return true;
    });
    this.renderTable();
    this.renderDrawer();
  }

  private async load(): Promise<void> {
    this.loading = true;
    this.forbidden = false;
    this.errorMsg = null;
    this.renderTable();
    try {
      const items = await listOpsAudit(this.ctx.api, {});
      if (this.destroyed) return;
      this.allItems = items;
      this.loading = false;
      this.populateFilterOptions();
      this.applyClientFiltersAndRender();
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
      this.verifyError = null;
      this.renderVerifyBanner();
    } catch (err) {
      this.verifyError = err instanceof Error ? err.message : "Verify chain failed";
      this.renderVerifyBanner();
      this.ctx.toast.error(this.verifyError);
    }
  }

  private renderVerifyBanner(): void {
    clear(this.verifyBanner);
    if (this.verifyError) {
      this.verifyBanner.append(
        noticeBanner({
          kind: "warning",
          message: `Hash-chain verification unavailable: ${this.verifyError}`,
        }),
      );
      return;
    }
    const res = this.verifyRes;
    if (!res) {
      this.verifyBanner.append(
        noticeBanner({
          kind: "info",
          message: "Hash-chain status: Not verified yet. Click Verify Chain to compute integrity verification.",
        }),
      );
      return;
    }
    if (res.valid) {
      if (res.checkedRows === 0) {
        this.verifyBanner.append(
          noticeBanner({
            kind: "info",
            message: "No audit entries yet, nothing to verify.",
          }),
        );
        return;
      }
      const age = this.scheduledStatus
        ? ` | last verified ${formatDateTime(this.scheduledStatus.lastVerifiedAt)}${this.scheduledStatus.anchorStale ? " (anchor stale)" : ""}`
        : "";
      const headText = res.latestHash ? shortHash(res.latestHash, 16) : "none";
      const copyBtn = h(
        "button",
        {
          type: "button",
          class: "btn btn-sm",
          ariaLabel: "Copy head hash",
          onClick: () => {
            void navigator.clipboard?.writeText(res.latestHash ?? "").then(
              () => this.ctx.toast.success("Head hash copied"),
              () => this.ctx.toast.error("Copy failed"),
            );
          },
        },
        "Copy",
      );
      this.verifyBanner.append(
        noticeBanner({
          kind: this.scheduledStatus?.anchorStale ? "warning" : "ok",
          message: `Hash-chain verified: ${res.checkedRows} row(s), head ${headText}${age}.`,
          action: res.latestHash ? copyBtn : null,
        }),
      );
    } else {
      this.verifyBanner.append(
        noticeBanner({
          kind: "danger",
          message: `Hash-chain NOT verified (broken at seq ${res.firstBrokenSeq ?? "?"}: ${res.reason ?? "hash mismatch"}).`,
        }),
      );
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
        h("td", {}, item.nodeId ?? "-"),
        h("td", {}, item.tool ?? "-"),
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
