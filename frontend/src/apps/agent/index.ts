// Ops Agent single chat window: persistent conversations, multi-node scope selector,
// live SSE streaming, node-tagged tool calls, inline one-click approvals, cancel, and run cost.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import {
  cancelOpsRun,
  createConversation,
  decideApproval,
  deleteConversation,
  formatArgsSummary,
  formatCountdown,
  getConversation,
  getRunDetail,
  isTerminalRunStatus,
  listConversations,
  listOpsNodes,
  shortHash,
  startScopedOpsRun,
  updateConversation,
  type ConversationRunBundle,
  type OpsApproval,
  fetchOpsUsage,
  type OpsConversation,
  type OpsNode,
  type OpsStep,
  type OpsUsageReport,
} from "../ops/api";

class OpsAgentView {
  private nodes: OpsNode[] = [];
  private conversations: OpsConversation[] = [];
  private activeConv: OpsConversation | null = null;
  private bundles: ConversationRunBundle[] = [];
  private scopeMode: "all" | "selected" | "single" = "all";
  private selectedNodeIds = new Set<string>();
  private singleNodeId = "";

  private sse: EventSource | null = null;
  private activeRunId: string | null = null;
  private countdownTimer: number | null = null;
  private loading = true;
  private errorMsg: string | null = null;
  private forbidden = false;
  private destroyed = false;

  private scopeModeSelect!: HTMLSelectElement;
  private singleNodeSelect!: HTMLSelectElement;
  private multiNodeHost!: HTMLElement;
  private promptInput!: HTMLTextAreaElement;
  private submitBtn!: HTMLButtonElement;
  private cancelBtn!: HTMLButtonElement;
  private convList!: HTMLElement;
  private streamPane!: HTMLElement;
  private statusBanner!: HTMLElement;
  private usagePill!: HTMLElement;
  private usageReport: OpsUsageReport | null = null;

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-agent-app");

    const header = h("div", { class: "ops-toolbar ops-scope-bar" });
    this.scopeModeSelect = h("select", {
      class: "ops-select",
      ariaLabel: "Node scope mode",
    });
    this.scopeModeSelect.append(
      h("option", { value: "all" }, "All authorized nodes"),
      h("option", { value: "selected" }, "Selected nodes"),
      h("option", { value: "single" }, "Single node"),
    );
    this.scopeModeSelect.addEventListener("change", () => {
      const val = this.scopeModeSelect.value;
      this.scopeMode = val === "single" || val === "selected" ? val : "all";
      this.renderScopeControls();
      void this.persistScopeToConversation();
    });

    this.singleNodeSelect = h("select", {
      class: "ops-select hidden",
      ariaLabel: "Target node",
    });
    this.singleNodeSelect.addEventListener("change", () => {
      this.singleNodeId = this.singleNodeSelect.value;
      void this.persistScopeToConversation();
    });

    this.multiNodeHost = h("div", { class: "ops-scope-chips hidden" });

    const newChatBtn = h(
      "button",
      { class: "btn btn-sm", type: "button" },
      "+ New Chat",
    );
    newChatBtn.addEventListener("click", () => void this.handleNewConversation());

    const refreshBtn = h(
      "button",
      { class: "btn btn-sm", type: "button" },
      "Refresh",
    );
    refreshBtn.addEventListener("click", () => void this.loadInitial());

    this.cancelBtn = h(
      "button",
      { class: "btn btn-sm btn-danger hidden", type: "button" },
      "Cancel Run",
    );
    this.cancelBtn.addEventListener("click", () => void this.handleCancel());

    this.usagePill = h("span", { class: "ops-badge", style: "margin-left:auto" }, "Usage: —");

    header.append(
      h("label", { class: "ops-field-label" }, "Scope:"),
      this.scopeModeSelect,
      this.singleNodeSelect,
      this.multiNodeHost,
      newChatBtn,
      refreshBtn,
      this.cancelBtn,
      this.usagePill,
    );

    const composer = h("form", { class: "ops-composer" });
    this.promptInput = h("textarea", {
      class: "ops-textarea",
      placeholder: "Ask the Ops Agent to inspect or remediate nodes in scope…",
      ariaLabel: "Ops Agent prompt",
    });
    this.promptInput.rows = 3;
    this.submitBtn = h(
      "button",
      { class: "btn btn-primary", type: "submit" },
      "Send",
    );
    composer.append(this.promptInput, this.submitBtn);
    composer.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      void this.handleStart();
    });
    this.promptInput.addEventListener("keydown", (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
        e.preventDefault();
        void this.handleStart();
      }
    });

    this.statusBanner = h("div", { class: "ops-banner hidden" });

    const body = h("div", { class: "ops-split" });
    const sidebar = h("aside", { class: "ops-sidebar", ariaLabel: "Conversations" });
    sidebar.append(h("div", { class: "ops-section-title" }, "Conversations"));
    this.convList = h("div", { class: "ops-list" });
    sidebar.append(this.convList);

    this.streamPane = h("section", { class: "ops-stream", ariaLive: "polite" });
    body.append(sidebar, this.streamPane);

    root.append(header, this.statusBanner, composer, body);
    this.countdownTimer = window.setInterval(() => this.refreshCountdowns(), 1000);
    void this.loadInitial();
  }

  destroy(): void {
    this.destroyed = true;
    this.closeSse();
    if (this.countdownTimer !== null) {
      window.clearInterval(this.countdownTimer);
      this.countdownTimer = null;
    }
  }

  private closeSse(): void {
    if (this.sse) {
      this.sse.close();
      this.sse = null;
    }
  }

  private async loadInitial(): Promise<void> {
    this.loading = true;
    this.errorMsg = null;
    this.forbidden = false;
    this.render();
    try {
      const [nodes, convs] = await Promise.all([
        listOpsNodes(this.ctx.api),
        listConversations(this.ctx.api),
      ]);
      if (this.destroyed) return;
      this.nodes = nodes.filter((n) => n.status !== "revoked");
      this.conversations = convs;
      void this.refreshUsage();
      if (!this.singleNodeId && this.nodes[0]) {
        this.singleNodeId = this.nodes[0].id;
      }
      if (this.activeConv) {
        await this.selectConversation(this.activeConv.id);
      } else if (convs[0]) {
        await this.selectConversation(convs[0].id);
      } else {
        this.bundles = [];
      }
    } catch (err) {
      if (err instanceof ApiError && err.status === 403) {
        this.forbidden = true;
      } else {
        this.errorMsg = err instanceof Error ? err.message : String(err);
      }
    } finally {
      this.loading = false;
      this.render();
    }
  }

  private async handleNewConversation(): Promise<void> {
    try {
      const scopeIds = this.currentScopeNodeIds();
      const conv = await createConversation(this.ctx.api, {
        title: "New Ops Chat",
        scopeMode: this.scopeMode,
        scopeNodeIds: scopeIds,
      });
      this.conversations.unshift(conv);
      this.activeConv = conv;
      this.bundles = [];
      this.activeRunId = null;
      this.closeSse();
      this.render();
    } catch (err) {
      this.errorMsg = err instanceof Error ? err.message : String(err);
      this.render();
    }
  }

  private async selectConversation(convId: string): Promise<void> {
    this.closeSse();
    const detail = await getConversation(this.ctx.api, convId);
    if (this.destroyed) return;
    this.activeConv = detail.conversation;
    this.bundles = detail.runs;

    const mode = detail.conversation.scopeMode;
    this.scopeMode = mode === "single" || mode === "selected" ? mode : "all";
    this.scopeModeSelect.value = this.scopeMode;
    if (detail.conversation.scopeNodeIds.length > 0) {
      this.selectedNodeIds = new Set(detail.conversation.scopeNodeIds);
      if (this.scopeMode === "single" && detail.conversation.scopeNodeIds[0]) {
        this.singleNodeId = detail.conversation.scopeNodeIds[0];
      }
    }

    const activeBundle = [...this.bundles]
      .reverse()
      .find((b) => !isTerminalRunStatus(b.run.status));
    if (activeBundle) {
      this.activeRunId = activeBundle.run.id;
      this.openSse(activeBundle.run.id);
    } else {
      this.activeRunId = null;
    }
    this.render();
  }

  private async handleRenameConversation(conv: OpsConversation): Promise<void> {
    const next = window.prompt("Conversation title:", conv.title);
    if (!next || !next.trim() || next.trim() === conv.title) return;
    try {
      const updated = await updateConversation(this.ctx.api, conv.id, {
        title: next.trim(),
      });
      const idx = this.conversations.findIndex((c) => c.id === conv.id);
      if (idx >= 0) this.conversations[idx] = updated;
      if (this.activeConv?.id === conv.id) this.activeConv = updated;
      this.render();
    } catch (err) {
      this.errorMsg = err instanceof Error ? err.message : String(err);
      this.render();
    }
  }

  private async handleDeleteConversation(conv: OpsConversation): Promise<void> {
    try {
      await deleteConversation(this.ctx.api, conv.id);
      this.conversations = this.conversations.filter((c) => c.id !== conv.id);
      if (this.activeConv?.id === conv.id) {
        this.activeConv = null;
        this.bundles = [];
        this.activeRunId = null;
        this.closeSse();
        if (this.conversations[0]) {
          await this.selectConversation(this.conversations[0].id);
          return;
        }
      }
      this.render();
    } catch (err) {
      this.errorMsg = err instanceof Error ? err.message : String(err);
      this.render();
    }
  }

  private currentScopeNodeIds(): string[] {
    if (this.scopeMode === "single") {
      return this.singleNodeId ? [this.singleNodeId] : [];
    }
    if (this.scopeMode === "selected") {
      return Array.from(this.selectedNodeIds);
    }
    return this.nodes.map((n) => n.id);
  }

  private async persistScopeToConversation(): Promise<void> {
    if (!this.activeConv) return;
    try {
      const updated = await updateConversation(this.ctx.api, this.activeConv.id, {
        scopeMode: this.scopeMode,
        scopeNodeIds: this.currentScopeNodeIds(),
      });
      this.activeConv = updated;
    } catch {
      // Non-fatal UI sync.
    }
  }

  private openSse(runId: string): void {
    this.closeSse();
    const es = new EventSource(`/api/ops/runs/${encodeURIComponent(runId)}/events`);
    const refresh = () => {
      void this.refreshActiveRun(runId);
    };
    es.onmessage = refresh;
    es.addEventListener("ops.run", refresh);
    es.onerror = () => {
      const bundle = this.bundles.find((b) => b.run.id === runId);
      if (bundle && isTerminalRunStatus(bundle.run.status)) {
        this.closeSse();
      }
    };
    this.sse = es;
  }

  private async refreshActiveRun(runId: string): Promise<void> {
    try {
      const detail = await getRunDetail(this.ctx.api, runId);
      if (this.destroyed) return;
      const idx = this.bundles.findIndex((b) => b.run.id === runId);
      const nextBundle: ConversationRunBundle = {
        run: detail.run,
        steps: detail.steps,
        approvals: detail.approvals ?? [],
      };
      if (idx >= 0) {
        this.bundles[idx] = nextBundle;
      } else {
        this.bundles.push(nextBundle);
      }
      if (isTerminalRunStatus(detail.run.status)) {
        this.closeSse();
        if (this.activeRunId === runId) {
          this.activeRunId = null;
        }
      }
      this.render();
    } catch {
      // Keep stream open for transient errors.
    }
  }

  private async handleStart(): Promise<void> {
    const prompt = this.promptInput.value.trim();
    if (!prompt) return;

    const scopeIds = this.currentScopeNodeIds();
    if (scopeIds.length === 0) {
      this.errorMsg = "Select at least one enrolled node in scope.";
      this.render();
      return;
    }
    const anyOnline = this.nodes.some(
      (n) => scopeIds.includes(n.id) && n.online,
    );
    if (!anyOnline) {
      this.errorMsg = "All nodes in the selected scope are currently offline.";
      this.render();
      return;
    }

    this.errorMsg = null;
    this.submitBtn.disabled = true;
    try {
      const run = await startScopedOpsRun(this.ctx.api, {
        conversationId: this.activeConv?.id,
        nodeId: this.scopeMode === "single" ? this.singleNodeId : undefined,
        scopeMode: this.scopeMode,
        scopeNodeIds: this.scopeMode === "selected" ? scopeIds : undefined,
        prompt,
      });
      this.promptInput.value = "";
      if (run.conversationId && !this.activeConv) {
        await this.loadInitial();
        await this.selectConversation(run.conversationId);
        return;
      }
      this.bundles.push({ run, steps: [], approvals: [] });
      this.activeRunId = run.id;
      this.openSse(run.id);
      this.render();
    } catch (err) {
      this.errorMsg = err instanceof Error ? err.message : String(err);
      this.render();
    } finally {
      this.submitBtn.disabled = false;
    }
  }

  private async handleCancel(): Promise<void> {
    if (!this.activeRunId) return;
    try {
      const updated = await cancelOpsRun(this.ctx.api, this.activeRunId);
      const b = this.bundles.find((x) => x.run.id === updated.id);
      if (b) b.run = updated;
      this.closeSse();
      this.activeRunId = null;
      this.render();
    } catch (err) {
      this.errorMsg = err instanceof Error ? err.message : String(err);
      this.render();
    }
  }

  private nodeLabel(nodeId: string): string {
    return this.nodes.find((n) => n.id === nodeId)?.label ?? nodeId;
  }

  private renderScopeControls(): void {
    this.scopeModeSelect.value = this.scopeMode;
    this.singleNodeSelect.classList.toggle("hidden", this.scopeMode !== "single");
    this.multiNodeHost.classList.toggle("hidden", this.scopeMode !== "selected");

    clear(this.singleNodeSelect);
    for (const n of this.nodes) {
      const opt = h(
        "option",
        { value: n.id },
        `${n.label} (${n.online ? "online" : "offline"})`,
      );
      if (n.id === this.singleNodeId) opt.selected = true;
      this.singleNodeSelect.append(opt);
    }

    clear(this.multiNodeHost);
    for (const n of this.nodes) {
      const cb = h("input", {
        type: "checkbox",
        checked: this.selectedNodeIds.has(n.id),
      });
      cb.addEventListener("change", () => {
        if (cb.checked) this.selectedNodeIds.add(n.id);
        else this.selectedNodeIds.delete(n.id);
        this.renderOfflineBanner();
        void this.persistScopeToConversation();
      });
      this.multiNodeHost.append(
        h(
          "label",
          { class: "ops-scope-chip" },
          cb,
          h("span", {}, `${n.label}${n.online ? "" : " (offline)"}`),
        ),
      );
    }

    this.renderOfflineBanner();
  }

  private renderOfflineBanner(): void {
    const scopeIds = this.currentScopeNodeIds();
    const scopedNodes = this.nodes.filter((n) => scopeIds.includes(n.id));
    const offlineCount = scopedNodes.filter((n) => !n.online).length;
    const allOffline = scopedNodes.length > 0 && offlineCount === scopedNodes.length;

    if (this.forbidden) {
      this.statusBanner.className = "ops-banner ops-banner-error";
      this.statusBanner.textContent = "You do not have permission (ops.run) to run the Ops Agent.";
      this.submitBtn.disabled = true;
    } else if (this.errorMsg) {
      this.statusBanner.className = "ops-banner ops-banner-error";
      this.statusBanner.textContent = this.errorMsg;
      this.submitBtn.disabled = false;
    } else if (this.nodes.length === 0 && !this.loading) {
      this.statusBanner.className = "ops-banner ops-banner-warn";
      this.statusBanner.textContent = "No enrolled nodes available. Enroll a node in Fleet first.";
      this.submitBtn.disabled = true;
    } else if (allOffline) {
      this.statusBanner.className = "ops-banner ops-banner-warn";
      this.statusBanner.textContent = "Selected node(s) are offline. Reconnect the node agent before running.";
      this.submitBtn.disabled = true;
    } else if (offlineCount > 0) {
      this.statusBanner.className = "ops-banner ops-banner-warn";
      this.statusBanner.textContent = `${offlineCount} node(s) in scope are offline and cannot accept actions.`;
      this.submitBtn.disabled = false;
    } else {
      this.statusBanner.className = "ops-banner hidden";
      this.statusBanner.textContent = "";
      this.submitBtn.disabled = false;
    }
  }

  private refreshCountdowns(): void {
    const nodes = this.streamPane.querySelectorAll<HTMLElement>("[data-expires-at]");
    const now = Date.now();
    nodes.forEach((el) => {
      const ts = Number(el.dataset.expiresAt ?? "0");
      if (ts > 0) el.textContent = `Expires in: ${formatCountdown(ts, now)}`;
    });
  }

  private render(): void {
    this.renderScopeControls();
    this.cancelBtn.classList.toggle("hidden", !this.activeRunId);

    clear(this.convList);
    if (this.conversations.length === 0) {
      this.convList.append(h("div", { class: "ops-empty" }, "No conversations yet."));
    } else {
      for (const conv of this.conversations) {
        const isActive = this.activeConv?.id === conv.id;
        const row = h("div", {
          class: `ops-list-item ops-conv-item${isActive ? " active" : ""}`,
        });
        const selectBtn = h(
          "button",
          { class: "ops-conv-select", type: "button" },
          h("div", { class: "ops-list-title" }, conv.title),
          h(
            "div",
            { class: "ops-list-meta" },
            `${conv.scopeMode} · ${formatDateTime(conv.updatedAt)}`,
          ),
        );
        selectBtn.addEventListener("click", () => void this.selectConversation(conv.id));

        const renameBtn = h(
          "button",
          { class: "btn btn-sm", type: "button", title: "Rename conversation" },
          "Rename",
        );
        renameBtn.addEventListener("click", () => void this.handleRenameConversation(conv));

        const delBtn = h(
          "button",
          { class: "btn btn-sm btn-danger", type: "button", title: "Delete conversation" },
          "×",
        );
        delBtn.addEventListener("click", () => void this.handleDeleteConversation(conv));

        row.append(selectBtn, h("div", { class: "ops-conv-actions" }, renameBtn, delBtn));
        this.convList.append(row);
      }
    }

    clear(this.streamPane);
    if (this.loading) {
      this.streamPane.append(h("div", { class: "ops-empty" }, "Loading Ops Agent…"));
      return;
    }
    if (this.bundles.length === 0) {
      this.streamPane.append(
        h(
          "div",
          { class: "ops-empty" },
          "Select a node scope above and send a prompt to start a conversation.",
        ),
      );
      return;
    }

    for (const bundle of this.bundles) {
      const { run, steps, approvals } = bundle;
      const runBlock = h("div", { class: "ops-chat-turn" });
      runBlock.append(
        h(
          "div",
          { class: "ops-chat-user" },
          h("div", { class: "ops-step-head" }, h("span", { class: "ops-badge" }, "you"), run.prompt),
        ),
      );

      const costText =
        typeof run.costUsd === "number" && run.costUsd > 0
          ? ` · $${run.costUsd.toFixed(4)}`
          : run.inputTokens + run.outputTokens > 0 && run.model && !run.model.includes("free") && !run.model.startsWith("deepseek-")
            ? " · price unknown"
            : "";
      runBlock.append(
        h(
          "div",
          { class: "ops-run-header" },
          h("span", { class: `ops-badge status-${run.status}` }, run.status),
          h(
            "span",
            { class: "ops-meta" },
            `${run.model} · prompt ${run.promptVersion} · ${run.inputTokens + run.outputTokens} tok${costText}`,
          ),
        ),
      );

      for (const step of steps) {
        if (step.stepType === "approval_wait" && step.approvalId) {
          const matched = approvals.find((a) => a.id === step.approvalId);
          if (matched) {
            runBlock.append(this.renderInlineApprovalCard(matched, run.id));
            continue;
          }
        }
        runBlock.append(this.renderStepCard(step));
      }

      if (run.finalSummary) {
        runBlock.append(
          h(
            "div",
            { class: "ops-summary" },
            h("div", { class: "ops-section-title" }, "Assistant Summary"),
            h("pre", { class: "ops-pre" }, run.finalSummary),
          ),
        );
      } else if (run.error) {
        runBlock.append(h("div", { class: "ops-banner ops-banner-error" }, run.error));
      }
      this.streamPane.append(runBlock);
    }
  }

  private renderStepCard(step: OpsStep): HTMLElement {
    const argsObj =
      step.args && typeof step.args === "object"
        ? (step.args as Record<string, unknown>)
        : null;
    const outObj =
      step.output && typeof step.output === "object"
        ? (step.output as Record<string, unknown>)
        : null;
    const nodeLabel =
      (argsObj?.nodeLabel as string) ||
      (outObj?.nodeLabel as string) ||
      (argsObj?.nodeId as string) ||
      (outObj?.nodeId as string) ||
      "";

    const card = h("div", { class: "ops-step" });
    const head = h(
      "div",
      { class: "ops-step-head" },
      h("span", { class: "ops-badge" }, step.stepType),
      nodeLabel ? h("span", { class: "ops-node-badge" }, nodeLabel) : null,
      step.tool ? h("strong", {}, step.tool) : null,
      h("span", { class: `ops-badge status-${step.status}` }, step.status),
    );
    card.append(head);
    if (step.args) {
      card.append(h("pre", { class: "ops-pre" }, formatArgsSummary(step.args)));
    }
    if (step.output) {
      card.append(h("pre", { class: "ops-pre" }, formatArgsSummary(step.output)));
    }
    return card;
  }

  private renderInlineApprovalCard(a: OpsApproval, runId: string): HTMLElement {
    const card = h("div", { class: "ops-card ops-inline-approval" });
    const nodeName = this.nodeLabel(a.nodeId);
    const head = h(
      "div",
      { class: "ops-card-head" },
      h("span", { class: "ops-node-badge ops-node-prominent" }, nodeName),
      h("strong", {}, a.tool),
      h("span", { class: `ops-badge risk-${a.riskLevel}` }, `${a.riskLevel} risk`),
      h("span", { class: `ops-badge status-${a.status}` }, a.status),
    );
    const meta = h(
      "div",
      { class: "ops-meta" },
      `hash: ${shortHash(a.actionHash)} · `,
      h(
        "span",
        {
          dataset: { expiresAt: a.status === "pending" ? String(a.expiresAt) : "0" },
        },
        a.status === "pending"
          ? `Expires in: ${formatCountdown(a.expiresAt)}`
          : `Status: ${a.status}`,
      ),
    );
    const argsEl = h("pre", { class: "ops-pre" }, formatArgsSummary(a.args));
    card.append(head, meta, argsEl);

    if (a.status === "pending") {
      const actions = h("div", { class: "ops-actions" });
      const approveBtn = h(
        "button",
        { class: "btn btn-primary btn-sm", type: "button" },
        "Approve",
      );
      const denyBtn = h(
        "button",
        { class: "btn btn-danger btn-sm", type: "button" },
        "Deny",
      );

      approveBtn.addEventListener("click", () => {
        approveBtn.disabled = true;
        denyBtn.disabled = true;
        void (async () => {
          try {
            await decideApproval(this.ctx.api, a.id, "approve");
            await this.refreshActiveRun(runId);
          } catch (err) {
            if (err instanceof ApiError && err.status === 401) {
              const pw = window.prompt("Password re-authentication required for high-risk approval:");
              if (pw) {
                try {
                  await decideApproval(this.ctx.api, a.id, "approve", undefined, pw);
                  await this.refreshActiveRun(runId);
                  return;
                } catch (e2) {
                  this.errorMsg = e2 instanceof Error ? e2.message : String(e2);
                }
              }
            } else {
              this.errorMsg = err instanceof Error ? err.message : String(err);
            }
            approveBtn.disabled = false;
            denyBtn.disabled = false;
            this.render();
          }
        })();
      });

      denyBtn.addEventListener("click", () => {
        approveBtn.disabled = true;
        denyBtn.disabled = true;
        void (async () => {
          try {
            await decideApproval(this.ctx.api, a.id, "deny", "Denied in chat");
            await this.refreshActiveRun(runId);
          } catch (err) {
            this.errorMsg = err instanceof Error ? err.message : String(err);
            approveBtn.disabled = false;
            denyBtn.disabled = false;
            this.render();
          }
        })();
      });

      actions.append(approveBtn, denyBtn);
      card.append(actions);
    }
    return card;
  }

  private async refreshUsage(): Promise<void> {
    try {
      this.usageReport = await fetchOpsUsage(this.ctx.api);
      if (this.destroyed || !this.usageReport) return;
      const { today, budgets } = this.usageReport;
      const tokCap = budgets.perDayTokens > 0 ? `/${budgets.perDayTokens.toLocaleString()}` : "";
      const costCap = budgets.perDayCostUsd > 0 ? `/$${budgets.perDayCostUsd.toFixed(2)}` : "";
      this.usagePill.textContent = `Today: ${today.totalTokens.toLocaleString()}${tokCap} tok · $${today.costUsd.toFixed(4)}${costCap}`;
      this.usagePill.title = `Per-run limit: ${budgets.perRunTokens > 0 ? budgets.perRunTokens.toLocaleString() : "∞"} tok / $${budgets.perRunCostUsd > 0 ? budgets.perRunCostUsd.toFixed(2) : "∞"}`;
    } catch {
      // keep existing badge on transient errors
    }
  }
}

export const agentApp: AppDefinition = {
  id: "agent",
  name: "Ops Agent",
  description: "Single-chat AI Ops Agent with node scope selector, inline approvals, and persistent history.",
  icon: "sparkle",
  defaultSize: { w: 940, h: 620 },
  minSize: { w: 540, h: 420 },
  mount(ctx) {
    const view = new OpsAgentView(ctx);
    view.mount();
    return { destroy: () => view.destroy() };
  },
};
