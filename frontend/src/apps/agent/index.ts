// Ops Agent single-instance chat window: persistent conversations, multi-node scope selector,
// live SSE streaming, collapsible tool calls, inline approvals, sanitized markdown, and usage meter.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { relativeTime } from "../../core/format";
import { createApprovalCard } from "../ops/approval-card";
import { renderSafeMarkdown } from "../ops/markdown";
import {
  cancelOpsRun,
  createConversation,
  decideApproval,
  deleteConversation,
  fetchOpsUsage,
  formatArgsSummary,
  formatCountdown,
  getConversation,
  getRunDetail,
  isTerminalRunStatus,
  listConversations,
  listOpsNodes,
  startScopedOpsRun,
  updateConversation,
  type ConversationRunBundle,
  type OpsApproval,
  type OpsConversation,
  type OpsNode,
  type OpsRun,
  type OpsStep,
  type OpsUsageReport,
} from "../ops/api";

const SUGGESTED_PROMPTS: Array<{ label: string; prompt: string }> = [
  {
    label: "Health sweep",
    prompt: "Run a health sweep across the nodes in scope: check node overview, failed systemd units, and disk usage.",
  },
  {
    label: "Failed units",
    prompt: "Check for any failed systemd units and summarize recent journal errors for them.",
  },
  {
    label: "Disk & top processes",
    prompt: "Check disk usage and top CPU/memory processes on the nodes in scope.",
  },
  {
    label: "Listening ports",
    prompt: "List listening network ports and summarize firewall status on the nodes in scope.",
  },
];

export function autoConversationTitle(prompt: string, maxLen = 44): string {
  const clean = prompt.replace(/\s+/g, " ").trim();
  if (!clean) return "New Ops Chat";
  return clean.length > maxLen ? `${clean.slice(0, maxLen - 1)}…` : clean;
}

export function formatUsageMeter(report: OpsUsageReport): { text: string; title: string } {
  const { today, budgets } = report;
  const tokCap = budgets.perDayTokens > 0 ? `/${budgets.perDayTokens.toLocaleString()}` : "";
  const costCap = budgets.perDayCostUsd > 0 ? `/$${budgets.perDayCostUsd.toFixed(2)}` : "";
  return {
    text: `Today: ${today.totalTokens.toLocaleString()}${tokCap} tok · $${today.costUsd.toFixed(4)}${costCap}`,
    title: `Per-run limit: ${budgets.perRunTokens > 0 ? budgets.perRunTokens.toLocaleString() : "∞"} tok / $${budgets.perRunCostUsd > 0 ? budgets.perRunCostUsd.toFixed(2) : "∞"}`,
  };
}

export function extractAssistantReplyText(run: OpsRun, steps: OpsStep[]): string | null {
  if (run.finalSummary && run.finalSummary.trim()) {
    return run.finalSummary.trim();
  }
  const textStep = [...steps]
    .reverse()
    .find((s) => (s.stepType === "assistant" || s.stepType === "text") && s.output != null);
  if (!textStep) return null;
  if (typeof textStep.output === "string") return textStep.output.trim() || null;
  if (typeof textStep.output === "object" && textStep.output !== null) {
    const rec = textStep.output as Record<string, unknown>;
    if (typeof rec.text === "string" && rec.text.trim()) return rec.text.trim();
    if (typeof rec.summary === "string" && rec.summary.trim()) return rec.summary.trim();
  }
  return null;
}

function formatStepDuration(step: OpsStep, prevTs: number): string {
  const ms = Math.max(0, step.createdAt - prevTs);
  if (ms < 1000) return `${ms}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

export class OpsAgentView {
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
  private shouldAutoScroll = true;

  private scopeModeSelect!: HTMLSelectElement;
  private singleNodeSelect!: HTMLSelectElement;
  private multiNodeHost!: HTMLElement;
  private promptInput!: HTMLTextAreaElement;
  private submitBtn!: HTMLButtonElement;
  private stopBtn!: HTMLButtonElement;
  private convList!: HTMLElement;
  private streamPane!: HTMLElement;
  private statusBanner!: HTMLElement;
  private usagePill!: HTMLElement;
  private usageReport: OpsUsageReport | null = null;

  private readonly onWindowFocus = () => {
    void this.refreshUsage();
  };

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-agent-app");

    // Left sidebar: "New chat" at top + compact conversation list
    const sidebar = h("aside", { class: "ops-sidebar ops-agent-sidebar", ariaLabel: "Conversations" });
    const newChatBtn = h(
      "button",
      { class: "btn btn-primary btn-sm ops-new-chat-btn", type: "button" },
      "+ New chat",
    );
    newChatBtn.addEventListener("click", () => void this.handleNewConversation());
    this.convList = h("div", { class: "ops-list" });
    sidebar.append(newChatBtn, this.convList);

    // Main pane: header (scope + usage meter) -> scrollable thread -> fixed composer
    const mainPane = h("div", { class: "ops-agent-main" });

    const header = h("div", { class: "ops-toolbar ops-scope-bar ops-agent-header" });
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

    const refreshBtn = h(
      "button",
      { class: "btn btn-sm", type: "button" },
      "Refresh",
    );
    refreshBtn.addEventListener("click", () => void this.loadInitial());

    this.usagePill = h("span", { class: "ops-pill ops-usage-meter" }, "Today: —");

    header.append(
      h("label", { class: "ops-field-label" }, "Scope:"),
      this.scopeModeSelect,
      this.singleNodeSelect,
      this.multiNodeHost,
      refreshBtn,
      this.usagePill,
    );

    this.statusBanner = h("div", { class: "ops-banner hidden" });

    this.streamPane = h("section", { class: "ops-stream ops-thread", ariaLive: "polite" });
    this.streamPane.addEventListener("scroll", () => {
      const gap = this.streamPane.scrollHeight - this.streamPane.scrollTop - this.streamPane.clientHeight;
      this.shouldAutoScroll = gap < 48;
    });

    const composer = h("form", { class: "ops-composer ops-composer-bar" });
    this.promptInput = h("textarea", {
      class: "ops-textarea ops-composer-input",
      placeholder: "Ask Ops Agent… (Enter to send, Shift+Enter for newline)",
      ariaLabel: "Ops Agent prompt",
      rows: 1,
    });
    this.promptInput.addEventListener("input", () => this.autoResizeComposer());
    this.promptInput.addEventListener("keydown", (e: KeyboardEvent) => {
      if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
        e.preventDefault();
        void this.handleStart();
      }
    });

    this.stopBtn = h(
      "button",
      { class: "btn btn-danger btn-sm hidden", type: "button" },
      "Stop",
    );
    this.stopBtn.addEventListener("click", () => void this.handleCancel());

    this.submitBtn = h(
      "button",
      { class: "btn btn-primary btn-sm", type: "submit" },
      "Send",
    );

    composer.append(this.promptInput, this.stopBtn, this.submitBtn);
    composer.addEventListener("submit", (e: Event) => {
      e.preventDefault();
      void this.handleStart();
    });

    mainPane.append(header, this.statusBanner, this.streamPane, composer);

    const split = h("div", { class: "ops-split ops-agent-split" }, sidebar, mainPane);
    root.append(split);

    this.countdownTimer = window.setInterval(() => this.refreshCountdowns(), 1000);
    window.addEventListener("focus", this.onWindowFocus);
    this.ctx.onReopen(() => {
      void this.refreshUsage();
    });
    void this.loadInitial();
  }

  destroy(): void {
    this.destroyed = true;
    this.closeSse();
    if (this.countdownTimer !== null) {
      window.clearInterval(this.countdownTimer);
      this.countdownTimer = null;
    }
    window.removeEventListener("focus", this.onWindowFocus);
  }

  private autoResizeComposer(): void {
    this.promptInput.style.height = "auto";
    const next = Math.min(160, Math.max(38, this.promptInput.scrollHeight));
    this.promptInput.style.height = `${next}px`;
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
      if (this.activeConv && convs.some((c) => c.id === this.activeConv?.id)) {
        await this.selectConversation(this.activeConv.id);
      } else if (convs[0]) {
        await this.selectConversation(convs[0].id);
      } else {
        this.activeConv = null;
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
    // Do not create an empty duplicate chat if the current chat is already empty.
    if (this.activeConv && this.bundles.length === 0) {
      this.promptInput.focus();
      return;
    }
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
      this.shouldAutoScroll = true;
      this.render();
      this.promptInput.focus();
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
    this.shouldAutoScroll = true;
    this.render();
  }

  private async handleRenameConversation(conv: OpsConversation): Promise<void> {
    const next = window.prompt("Conversation title:", this.displayConvTitle(conv));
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
    const title = this.displayConvTitle(conv);
    if (!window.confirm(`Delete conversation "${title}"?`)) return;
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

  private scopeLabel(mode: string, nodeIds: string[]): string {
    if (mode === "single") {
      return nodeIds[0] ? this.nodeLabel(nodeIds[0]) : "Single node";
    }
    if (mode === "selected") {
      return `${nodeIds.length} selected`;
    }
    return "All nodes";
  }

  private displayConvTitle(conv: OpsConversation): string {
    if (conv.title && conv.title !== "New Ops Chat") {
      return conv.title;
    }
    if (this.activeConv?.id === conv.id && this.bundles[0]?.run.prompt) {
      return autoConversationTitle(this.bundles[0].run.prompt);
    }
    return conv.title || "New Ops Chat";
  }

  private async persistScopeToConversation(): Promise<void> {
    if (!this.activeConv) return;
    try {
      const updated = await updateConversation(this.ctx.api, this.activeConv.id, {
        scopeMode: this.scopeMode,
        scopeNodeIds: this.currentScopeNodeIds(),
      });
      this.activeConv = updated;
      const idx = this.conversations.findIndex((c) => c.id === updated.id);
      if (idx >= 0) this.conversations[idx] = updated;
      this.renderSidebar();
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
        void this.refreshUsage();
      }
      this.render();
    } catch {
      // Keep stream open for transient errors.
    }
  }

  private async handleStart(overridePrompt?: string): Promise<void> {
    const prompt = (overridePrompt ?? this.promptInput.value).trim();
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
      if (!overridePrompt) {
        this.promptInput.value = "";
        this.autoResizeComposer();
      }
      this.shouldAutoScroll = true;

      if (run.conversationId && !this.activeConv) {
        await this.loadInitial();
        await this.selectConversation(run.conversationId);
        return;
      }

      if (this.activeConv && this.activeConv.title === "New Ops Chat") {
        const nextTitle = autoConversationTitle(prompt);
        void updateConversation(this.ctx.api, this.activeConv.id, { title: nextTitle }).then(
          (updated) => {
            if (this.activeConv?.id === updated.id) this.activeConv = updated;
            const idx = this.conversations.findIndex((c) => c.id === updated.id);
            if (idx >= 0) this.conversations[idx] = updated;
            this.renderSidebar();
          },
          () => {},
        );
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
      void this.refreshUsage();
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
      this.statusBanner.className = "ops-banner ops-banner--error";
      this.statusBanner.textContent = "You do not have permission (ops.run) to run the Ops Agent.";
      this.submitBtn.disabled = true;
    } else if (this.errorMsg) {
      this.statusBanner.className = "ops-banner ops-banner--error";
      this.statusBanner.textContent = this.errorMsg;
      this.submitBtn.disabled = false;
    } else if (this.nodes.length === 0 && !this.loading) {
      this.statusBanner.className = "ops-banner ops-banner--warn";
      this.statusBanner.textContent = "No enrolled nodes available. Enroll a node in Fleet first.";
      this.submitBtn.disabled = true;
    } else if (allOffline) {
      this.statusBanner.className = "ops-banner ops-banner--warn";
      this.statusBanner.textContent = "Selected node(s) are offline. Reconnect the node agent before running.";
      this.submitBtn.disabled = true;
    } else if (offlineCount > 0) {
      this.statusBanner.className = "ops-banner ops-banner--warn";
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
      if (ts > 0) el.textContent = `Expires in ${formatCountdown(ts, now)}`;
    });
  }

  private renderSidebar(): void {
    clear(this.convList);
    if (this.conversations.length === 0) {
      this.convList.append(h("div", { class: "ops-empty ops-conv-empty" }, "No chats yet"));
      return;
    }
    for (const conv of this.conversations) {
      const isActive = this.activeConv?.id === conv.id;
      const title = this.displayConvTitle(conv);
      const row = h("div", {
        class: `ops-list-item ops-conv-item${isActive ? " is-active" : ""}`,
      });
      const selectBtn = h(
        "button",
        { class: "ops-conv-select", type: "button" },
        h("div", { class: "ops-conv-title" }, title),
        h(
          "div",
          { class: "ops-conv-meta" },
          `${relativeTime(conv.updatedAt)} · ${this.scopeLabel(conv.scopeMode, conv.scopeNodeIds)}`,
        ),
      );
      selectBtn.addEventListener("click", () => void this.selectConversation(conv.id));

      const renameBtn = h(
        "button",
        { class: "ops-conv-action-btn", type: "button", title: "Rename chat", ariaLabel: `Rename ${title}` },
        "✎",
      );
      renameBtn.addEventListener("click", (e: Event) => {
        e.stopPropagation();
        void this.handleRenameConversation(conv);
      });

      const delBtn = h(
        "button",
        { class: "ops-conv-action-btn ops-conv-action-del", type: "button", title: "Delete chat", ariaLabel: `Delete ${title}` },
        "✕",
      );
      delBtn.addEventListener("click", (e: Event) => {
        e.stopPropagation();
        void this.handleDeleteConversation(conv);
      });

      row.append(selectBtn, h("div", { class: "ops-conv-actions" }, renameBtn, delBtn));
      this.convList.append(row);
    }
  }

  private renderEmptyState(): HTMLElement {
    const wrap = h("div", { class: "ops-agent-empty" });
    wrap.append(
      h("h3", { class: "ops-agent-empty-title" }, "Ops Agent"),
      h("p", { class: "ops-muted" }, "Select a node scope above and ask a question or pick a quick check:"),
    );
    const grid = h("div", { class: "ops-prompt-chips" });
    for (const item of SUGGESTED_PROMPTS) {
      const btn = h("button", { type: "button", class: "ops-prompt-chip" }, item.label);
      btn.addEventListener("click", () => {
        this.promptInput.value = item.prompt;
        this.autoResizeComposer();
        this.promptInput.focus();
      });
      grid.append(btn);
    }
    wrap.append(grid);
    return wrap;
  }

  private render(): void {
    this.renderScopeControls();
    this.stopBtn.classList.toggle("hidden", !this.activeRunId);
    this.renderSidebar();

    clear(this.streamPane);
    if (this.loading) {
      this.streamPane.append(h("div", { class: "ops-empty" }, "Loading Ops Agent…"));
      return;
    }
    if (this.bundles.length === 0) {
      this.streamPane.append(this.renderEmptyState());
      return;
    }

    for (const bundle of this.bundles) {
      const { run, steps, approvals } = bundle;
      const turn = h("div", { class: "ops-chat-turn" });

      // 1. User message bubble (right-aligned)
      turn.append(
        h(
          "div",
          { class: "ops-msg-row ops-msg-row--user" },
          h("div", { class: "ops-bubble ops-bubble--user" }, run.prompt),
        ),
      );

      // 2. Tool calls (compact collapsible rows) and inline approval cards
      let prevTs = run.startedAt ?? run.createdAt;
      for (const step of steps) {
        if (step.stepType === "approval_wait" && step.approvalId) {
          const matched = approvals.find((a) => a.id === step.approvalId);
          if (matched) {
            turn.append(this.renderInlineApprovalCard(matched, run.id));
            prevTs = step.createdAt;
            continue;
          }
        }
        // Skip raw assistant/text steps from being rendered as duplicate raw cards
        if (step.stepType === "assistant" || step.stepType === "text") {
          prevTs = step.createdAt;
          continue;
        }
        turn.append(this.renderToolRow(step, prevTs));
        prevTs = step.createdAt;
      }

      // 3. Active working indicator
      const isWorking = !isTerminalRunStatus(run.status) && run.status !== "waiting_approval";
      if (isWorking) {
        turn.append(
          h(
            "div",
            { class: "ops-working-indicator" },
            h("span", { class: "ops-working-dot", ariaHidden: true }),
            h("span", {}, run.status === "queued" ? "Queued…" : "Working…"),
          ),
        );
      }

      // 4. Single assistant reply bubble with sanitized markdown + View raw toggle
      const replyText = extractAssistantReplyText(run, steps);
      if (replyText) {
        const assistantBody = renderSafeMarkdown(replyText);
        const rawDetails = h(
          "details",
          { class: "ops-raw-toggle" },
          h("summary", {}, "View raw"),
          h("pre", { class: "ops-code" }, JSON.stringify({ finalSummary: run.finalSummary, steps }, null, 2)),
        );
        turn.append(
          h(
            "div",
            { class: "ops-msg-row ops-msg-row--assistant" },
            h("div", { class: "ops-bubble ops-bubble--assistant" }, assistantBody, rawDetails),
          ),
        );
      }

      // 5. Error line with Retry button
      if (run.error) {
        const retryBtn = h("button", { type: "button", class: "btn btn-sm" }, "Retry");
        retryBtn.addEventListener("click", () => {
          void this.handleStart(run.prompt);
        });
        turn.append(
          h(
            "div",
            { class: "ops-error-row" },
            h("span", { class: "ops-error-text" }, `Error: ${run.error}`),
            retryBtn,
          ),
        );
      }

      // 6. Small muted footer under each assistant reply
      const totalTok = run.inputTokens + run.outputTokens;
      const costText =
        typeof run.costUsd === "number" && run.costUsd > 0
          ? `$${run.costUsd.toFixed(4)}`
          : totalTok > 0 && run.model && !run.model.includes("free") && !run.model.startsWith("deepseek-")
            ? "price unknown"
            : "$0.0000";

      const footer = h(
        "div",
        { class: "ops-msg-footer" },
        h("span", { class: `ops-pill ops-pill--${run.status}` }, run.status),
        h("span", { class: "ops-footer-sep" }, "·"),
        h("span", {}, run.model || "—"),
        h("span", { class: "ops-footer-sep" }, "·"),
        h("span", {}, `${totalTok.toLocaleString()} tok`),
        h("span", { class: "ops-footer-sep" }, "·"),
        h("span", {}, costText),
        run.activeMs > 0 ? h("span", { class: "ops-footer-sep" }, "·") : null,
        run.activeMs > 0 ? h("span", {}, `${(run.activeMs / 1000).toFixed(1)}s`) : null,
      );
      turn.append(footer);

      this.streamPane.append(turn);
    }

    if (this.shouldAutoScroll) {
      this.streamPane.scrollTop = this.streamPane.scrollHeight;
    }
  }

  private renderToolRow(step: OpsStep, prevTs: number): HTMLElement {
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
    const statusLabel = step.status === "completed" ? "ok" : step.status;
    const toolName = step.tool || step.stepType;

    const summary = h(
      "summary",
      { class: "ops-tool-summary" },
      h("span", { class: "ops-tool-name" }, toolName),
      nodeLabel ? h("span", { class: "ops-node-badge" }, this.nodeLabel(nodeLabel)) : null,
      h("span", { class: `ops-pill ops-pill--${step.status}` }, statusLabel),
      h("span", { class: "ops-muted ops-tool-dur" }, formatStepDuration(step, prevTs)),
    );

    const details = h("details", { class: "ops-tool-row" }, summary);
    const body = h("div", { class: "ops-tool-body" });
    if (step.args != null) {
      body.append(
        h("div", { class: "ops-muted" }, "Arguments"),
        h("pre", { class: "ops-code" }, formatArgsSummary(step.args)),
      );
    }
    if (step.output != null) {
      body.append(
        h("div", { class: "ops-muted" }, "Output"),
        h("pre", { class: "ops-code" }, formatArgsSummary(step.output)),
      );
    }
    details.append(body);
    return details;
  }

  private renderInlineApprovalCard(a: OpsApproval, runId: string): HTMLElement {
    return createApprovalCard(a, {
      inline: true,
      nodeLabel: this.nodeLabel(a.nodeId),
      onApprove: async () => {
        try {
          await decideApproval(this.ctx.api, a.id, "approve");
          await this.refreshActiveRun(runId);
        } catch (err) {
          if (err instanceof ApiError && err.status === 401) {
            const pw = window.prompt("Password re-authentication required for high-risk approval:");
            if (pw) {
              await decideApproval(this.ctx.api, a.id, "approve", undefined, pw);
              await this.refreshActiveRun(runId);
              return;
            }
          }
          this.errorMsg = err instanceof Error ? err.message : String(err);
          this.render();
        }
      },
      onReject: async () => {
        try {
          await decideApproval(this.ctx.api, a.id, "deny", "Denied in chat");
          await this.refreshActiveRun(runId);
        } catch (err) {
          this.errorMsg = err instanceof Error ? err.message : String(err);
          this.render();
        }
      },
    });
  }

  async refreshUsage(): Promise<void> {
    try {
      this.usageReport = await fetchOpsUsage(this.ctx.api);
      if (this.destroyed || !this.usageReport) return;
      const formatted = formatUsageMeter(this.usageReport);
      this.usagePill.textContent = formatted.text;
      this.usagePill.title = formatted.title;
    } catch {
      // keep existing badge on transient errors
    }
  }
}

export const agentApp: AppDefinition = {
  id: "agent",
  name: "Ops Agent",
  description: "Single-instance AI Ops Agent chat with node scope selector, inline approvals, and persistent history.",
  icon: "sparkle",
  singleton: true,
  defaultSize: { w: 960, h: 640 },
  minSize: { w: 460, h: 400 },
  mount(ctx) {
    const view = new OpsAgentView(ctx);
    view.mount();
    return { destroy: () => view.destroy() };
  },
};
