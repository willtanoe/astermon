// Ops Agent single-instance chat window: persistent conversations, multi-node scope selector,
// live SSE streaming, collapsible tool calls, inline approvals, sanitized markdown, and usage meter.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { getScope, subscribeScope } from "../../core/scope";
import { relativeTime } from "../../core/format";
import { createApprovalCard } from "../ops/approval-card";
import { renderSafeMarkdown } from "../ops/markdown";
import { card, openDrawer, pageHeader, statusPill } from "../../ui/primitives";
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
  private sseRunId: string | null = null;
  private sseRetryMs = 1000;
  private sseReconnectTimer: number | null = null;
  private pollTimer: number | null = null;
  private activeRunId: string | null = null;
  private countdownTimer: number | null = null;
  private runPhases = new Map<
    string,
    {
      phase: string;
      tool?: string;
      nodeLabel?: string;
      startedAt: number;
      queuePosition?: number;
      reason?: string;
      streamingText?: string;
    }
  >();
  private unsubEvents: Array<() => void> = [];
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
  private compactConvSelect: HTMLSelectElement | null = null;
  private compactHistoryHost: HTMLElement | null = null;
  private usageReport: OpsUsageReport | null = null;
  private llmConfigured: boolean | null = null;

  private readonly onWindowFocus = () => {
    void this.refreshUsage();
  };

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-agent-app");

    const guideBtn = h(
      "button",
      {
        type: "button",
        class: "btn btn-sm",
        onClick: () => this.openAgentGuideDrawer(),
      },
      "Guide & Safety Rules",
    );
    const topHeader = pageHeader({
      title: "Ops Agent",
      badge: statusPill({ status: "neutral", label: "Read-Only + Approval Gate" }),
      subtitle: "Read-only inspection runs directly; any mutating action requires explicit admin approval.",
      actions: [guideBtn],
    });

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

    this.usagePill = h("span", { class: "ops-pill ops-usage-meter" }, "Today: -");

    header.append(
      h("label", { class: "ops-field-label", title: "Choose which enrolled nodes this conversation can inspect." }, "Target nodes:"),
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

    const compact = Boolean((this.ctx.params as Record<string, unknown> | undefined)?.compact);
    root.classList.toggle("is-compact", compact);
    if (compact) {
      this.usagePill.classList.add("ops-usage-meter--compact");
      // Drawer layout: single column with the conversation history behind a
      // select. The full page keeps the two-column split.
      const convSelect = h("select", {
        class: "ops-select ops-agent-conv-select",
        ariaLabel: "Conversation history",
      }) as HTMLSelectElement;
      convSelect.addEventListener("change", () => {
        if (convSelect.value) void this.selectConversation(convSelect.value);
      });
      this.compactConvSelect = convSelect;
      this.compactHistoryHost = h(
        "div",
        { class: "ops-agent-compact-history" },
        h(
          "div",
          { class: "ops-agent-compact-actions" },
          newChatBtn,
          convSelect,
        ),
      );
      root.append(this.compactHistoryHost, topHeader, mainPane);
      this.renderCompactConversations();
    } else {
      const split = h("div", { class: "ops-split ops-agent-split" }, sidebar, mainPane);
      root.append(topHeader, split);
    }

    this.countdownTimer = window.setInterval(() => {
      this.refreshCountdowns();
      this.refreshLivePhaseTimers();
    }, 1000);
    window.addEventListener("focus", this.onWindowFocus);
    if (this.ctx.events?.on) {
      this.unsubEvents.push(
        this.ctx.events.on("ops.approval", () => {
          if (this.activeRunId) {
            void this.refreshActiveRun(this.activeRunId);
          }
        }),
      );
    }
    this.ctx.onReopen((params) => {
      const pNode = typeof (params as Record<string, unknown> | undefined)?.nodeId === "string"
        ? String((params as Record<string, unknown>).nodeId)
        : "";
      if (pNode) {
        this.scopeMode = "single";
        this.singleNodeId = pNode;
        this.scopeModeSelect.value = "single";
        this.renderScopeControls();
      }
      void this.refreshUsage();
    });
    const pInit = this.ctx.params as Record<string, unknown> | undefined;
    const initNode = typeof pInit?.nodeId === "string" ? pInit.nodeId : "";
    if (initNode) {
      this.scopeMode = "single";
      this.singleNodeId = initNode;
      this.scopeModeSelect.value = "single";
    } else {
      const gs = getScope();
      if (gs.kind === "node") {
        this.scopeMode = "single";
        this.singleNodeId = gs.nodeId;
        this.scopeModeSelect.value = "single";
      }
    }
    this.unsubEvents.push(
      subscribeScope((gs) => {
        if (gs.kind === "node") {
          this.scopeMode = "single";
          this.singleNodeId = gs.nodeId;
          this.scopeModeSelect.value = "single";
        } else if (gs.kind === "fleet") {
          this.scopeMode = "all";
          this.scopeModeSelect.value = "all";
        }
        this.renderScopeControls();
      }),
    );
    void this.loadInitial();
  }

  destroy(): void {
    this.destroyed = true;
    this.closeSse();
    if (this.countdownTimer !== null) {
      window.clearInterval(this.countdownTimer);
      this.countdownTimer = null;
    }
    for (const u of this.unsubEvents) u();
    this.unsubEvents = [];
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
    this.sseRunId = null;
    if (this.sseReconnectTimer !== null) {
      window.clearTimeout(this.sseReconnectTimer);
      this.sseReconnectTimer = null;
    }
    this.stopPollingFallback();
  }

  private startPollingFallback(runId: string): void {
    if (this.pollTimer !== null) return;
    this.pollTimer = window.setInterval(() => {
      if (this.destroyed || this.activeRunId !== runId) {
        this.stopPollingFallback();
        return;
      }
      void this.refreshActiveRun(runId);
    }, 2000);
  }

  private stopPollingFallback(): void {
    if (this.pollTimer !== null) {
      window.clearInterval(this.pollTimer);
      this.pollTimer = null;
    }
  }

  private openSse(runId: string): void {
    this.closeSse();
    this.sseRunId = runId;
    this.sseRetryMs = 1000;
    this.connectSse(runId);
  }

  private connectSse(runId: string): void {
    if (this.destroyed || this.sseRunId !== runId) return;
    const es = new EventSource(`/api/ops/runs/${encodeURIComponent(runId)}/events`);
    const onPayload = (ev: Event) => {
      this.stopPollingFallback();
      this.sseRetryMs = 1000;
      const msg = ev as MessageEvent<string>;
      if (msg.data) {
        try {
          const parsed = JSON.parse(msg.data) as Record<string, unknown>;
          this.handleSsePayload(runId, parsed);
        } catch {
          // ignore malformed payload
        }
      }
      void this.refreshActiveRun(runId);
    };

    es.onmessage = onPayload;
    for (const evtName of [
      "snapshot",
      "status",
      "tool_call",
      "tool_result",
      "approval_required",
      "approval_resolved",
      "text_delta",
      "completed",
      "failed",
      "cancelled",
      "timed_out",
      "resync",
      "update",
      "ops.run",
    ]) {
      es.addEventListener(evtName, onPayload);
    }

    es.onerror = () => {
      const bundle = this.bundles.find((b) => b.run.id === runId);
      if (bundle && isTerminalRunStatus(bundle.run.status)) {
        this.closeSse();
        return;
      }
      es.close();
      if (this.sse === es) this.sse = null;
      this.startPollingFallback(runId);
      if (this.sseReconnectTimer === null && !this.destroyed && this.sseRunId === runId) {
        const delay = this.sseRetryMs;
        this.sseRetryMs = Math.min(8000, this.sseRetryMs * 2);
        this.sseReconnectTimer = window.setTimeout(() => {
          this.sseReconnectTimer = null;
          this.connectSse(runId);
        }, delay);
      }
    };
    this.sse = es;
  }

  private handleSsePayload(runId: string, payload: Record<string, unknown>): void {
    const t = String(payload.type ?? "");
    const prev = this.runPhases.get(runId);
    if (t === "status") {
      const phase = String(payload.phase ?? payload.status ?? "running");
      this.runPhases.set(runId, {
        phase,
        startedAt: prev?.phase === phase ? prev.startedAt : Date.now(),
        queuePosition: typeof payload.queuePosition === "number" ? payload.queuePosition : prev?.queuePosition,
        reason: typeof payload.reason === "string" ? payload.reason : prev?.reason,
        streamingText: prev?.streamingText,
      });
    } else if (t === "tool_call") {
      this.runPhases.set(runId, {
        phase: "tool_call",
        tool: String(payload.tool ?? "tool"),
        nodeLabel: String(payload.nodeLabel ?? payload.nodeId ?? ""),
        startedAt: Date.now(),
        streamingText: prev?.streamingText,
      });
    } else if (t === "tool_result") {
      this.runPhases.set(runId, {
        phase: "thinking",
        startedAt: Date.now(),
        streamingText: prev?.streamingText,
      });
    } else if (t === "approval_required") {
      this.runPhases.set(runId, {
        phase: "waiting_approval",
        tool: String(payload.tool ?? ""),
        nodeLabel: String(payload.nodeLabel ?? payload.nodeId ?? ""),
        startedAt: Date.now(),
        streamingText: prev?.streamingText,
      });
    } else if (t === "approval_resolved") {
      this.runPhases.set(runId, {
        phase: "thinking",
        startedAt: Date.now(),
        streamingText: prev?.streamingText,
      });
    } else if (t === "text_delta" && typeof payload.text === "string") {
      this.runPhases.set(runId, {
        phase: prev?.phase ?? "finalizing",
        startedAt: prev?.startedAt ?? Date.now(),
        streamingText: `${prev?.streamingText ?? ""}${payload.text}`,
      });
    } else if (isTerminalRunStatus(t)) {
      this.runPhases.delete(runId);
    }
  }

  private openAgentGuideDrawer(): void {
    const modelLine = h("p", { class: "ops-muted" }, "Checking LLM sidecar & model status...");
    void this.ctx.api
      .get<{ sidecar?: { configured?: boolean; reachable?: boolean; model?: string; lastError?: string | null } }>("/api/hub/health")
      .then((res) => {
        const s = res.sidecar;
        if (!s?.configured) {
          modelLine.textContent = "Model: Not configured (set ASTERMON_LLM_API_KEY and model in Settings > Ops Model).";
        } else if (s.reachable) {
          modelLine.textContent = `Model: ${s.model || "configured"} (Sidecar reachable)`;
        } else {
          modelLine.textContent = `Model: ${s.model || "configured"} (Unavailable: ${s.lastError || "sidecar unreachable"})`;
        }
      })
      .catch(() => {
        modelLine.textContent = "Model state unavailable.";
      });

    openDrawer({
      title: "Ops Agent Guide & Safety Rules",
      subtitle: "How the assistant inspects nodes and requests approval for changes.",
      body: [
        card({
          title: "Current Model State",
          body: [modelLine],
        }),
        card({
          title: "What the Agent Can and Cannot Do",
          body: [
            h("p", { class: "small" }, "Can do: Run read-only inspection tools (node overview, journal_read, service_status, top_processes, listening_ports, df, meminfo) on nodes in your selected scope."),
            h("p", { class: "small" }, "Cannot do: Execute mutating actions directly, bypass node policy.toml allowlists, approve its own actions, or read hub secrets."),
          ],
        }),
        card({
          title: "Approval Flow & Safety Rules",
          body: [
            h("p", { class: "small" }, "1. When a fix is needed (e.g. restarting a failed service), the agent creates a single-use approval request."),
            h("p", { class: "small" }, "2. A human administrator reviews the exact tool, target node, and arguments, then approves or rejects."),
            h("p", { class: "small" }, "3. Only after human approval does the Hub sign an Ed25519 envelope for the node to execute."),
          ],
        }),
        card({
          title: "Example Prompts",
          body: SUGGESTED_PROMPTS.map((sp) =>
            h(
              "button",
              {
                type: "button",
                class: "btn btn-sm",
                onClick: () => {
                  this.promptInput.value = sp.prompt;
                  this.autoResizeComposer();
                  this.promptInput.focus();
                },
              },
              `${sp.label}: ${sp.prompt}`,
            ),
          ),
        }),
      ],
    });
  }

  // Gate the composer on the LLM state reported by /api/hub/health. When no
  // model is configured, Send is disabled and the reason is visible.
  private applyLlmGate(): void {
    if (this.llmConfigured === null) return;
    if (this.llmConfigured) {
      this.statusBanner.classList.add("hidden");
      this.submitBtn.disabled = false;
      this.submitBtn.removeAttribute("title");
      return;
    }
    this.statusBanner.classList.remove("hidden");
    this.statusBanner.className = "ops-banner ops-banner--warn ops-llm-not-configured";
    this.statusBanner.replaceChildren(
      h("strong", {}, "LLM not configured"),
      h("span", {}, " An administrator must set a model in Settings before the Ops Agent can run."),
      h("a", { class: "btn btn-sm", href: "#/settings/settings" }, "Open Settings"),
    );
    this.submitBtn.disabled = true;
    this.submitBtn.title = "Disabled: the Ops Agent LLM is not configured";
  }

  private async loadInitial(): Promise<void> {    this.loading = true;
    this.errorMsg = null;
    this.forbidden = false;
    this.render();
    try {
      const [nodes, convs, health] = await Promise.all([
        listOpsNodes(this.ctx.api),
        listConversations(this.ctx.api),
        this.ctx.api
          .get<{ sidecar?: { configured?: boolean; reachable?: boolean; model?: string } }>("/api/hub/health")
          .catch(() => null),
      ]);
      if (this.destroyed) return;
      this.llmConfigured = Boolean(health?.sidecar?.configured);
      this.applyLlmGate();
      this.nodes = nodes.filter((n) => n.status !== "revoked");
      this.conversations = convs;
      void this.refreshUsage();
      const localNode = this.nodes.find((n) => n.isLocal);
      if (!this.singleNodeId) {
        this.singleNodeId = localNode?.id ?? this.nodes[0]?.id ?? "";
      }
      if (this.activeConv && convs.some((c) => c.id === this.activeConv?.id)) {
        await this.selectConversation(this.activeConv.id);
      } else if (convs[0]) {
        await this.selectConversation(convs[0].id);
      } else {
        this.activeConv = null;
        this.bundles = [];
        if (localNode) {
          this.scopeMode = "single";
          this.singleNodeId = localNode.id;
        }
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
      if (this.activeConv) {
        this.activeConv.updatedAt = Math.max(this.activeConv.updatedAt, detail.run.finishedAt ?? detail.run.createdAt);
        const cidx = this.conversations.findIndex((c) => c.id === this.activeConv?.id);
        if (cidx >= 0) this.conversations[cidx] = this.activeConv;
      }
      if (isTerminalRunStatus(detail.run.status)) {
        this.closeSse();
        this.runPhases.delete(runId);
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
      const localTag = n.isLocal ? " · local" : "";
      const opt = h(
        "option",
        { value: n.id },
        `${n.label} (${n.online ? "online" : "offline"}${localTag})`,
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

  private refreshLivePhaseTimers(): void {
    if (!this.activeRunId) return;
    const phaseEl = this.streamPane.querySelector<HTMLElement>(`[data-phase-run="${this.activeRunId}"]`);
    if (!phaseEl) return;
    const bundle = this.bundles.find((b) => b.run.id === this.activeRunId);
    if (!bundle) return;
    const label = this.describeRunPhase(bundle.run);
    const textEl = phaseEl.querySelector<HTMLElement>(".ops-working-text");
    if (textEl) textEl.textContent = label;
    if (bundle.run.status === "queued" && Date.now() - bundle.run.createdAt >= 15_000) {
      const cancelInline = phaseEl.querySelector<HTMLElement>(".ops-queued-cancel");
      if (cancelInline) cancelInline.classList.remove("hidden");
    }
  }

  private describeRunPhase(run: OpsRun): string {
    const info = this.runPhases.get(run.id);
    const now = Date.now();
    if (run.status === "queued") {
      const waitedMs = now - run.createdAt;
      if (waitedMs >= 15_000 || info?.reason) {
        const reason = info?.reason ?? `waiting for a run slot${info?.queuePosition ? ` (position ${info.queuePosition})` : ""}`;
        return `Queued (${reason})`;
      }
      return "Queued…";
    }
    if (run.status === "waiting_approval" || info?.phase === "waiting_approval") {
      return "Waiting for approval…";
    }
    if (info?.phase === "tool_call" && info.tool) {
      const secs = ((now - info.startedAt) / 1000).toFixed(1);
      const node = info.nodeLabel ? ` on ${info.nodeLabel}` : "";
      return `Running ${info.tool}${node} (${secs}s)…`;
    }
    if (info?.phase === "starting_sidecar") return "Starting sidecar…";
    if (info?.phase === "thinking") return "Thinking…";
    if (info?.phase === "finalizing") return "Finalizing…";
    return "Working…";
  }

  private renderSidebar(): void {
    clear(this.convList);
    if (this.conversations.length === 0) {
      this.convList.append(h("div", { class: "ops-empty ops-conv-empty" }, "No chats yet"));
      this.renderCompactConversations();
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
    this.renderCompactConversations();
  }

  private renderCompactConversations(): void {
    const select = this.compactConvSelect;
    if (!select) return;
    select.replaceChildren();
    if (this.conversations.length === 0) {
      select.append(h("option", { value: "" }, "No chats yet"));
      return;
    }
    for (const conv of this.conversations) {
      const option = h("option", { value: conv.id }, this.displayConvTitle(conv)) as HTMLOptionElement;
      if (this.activeConv?.id === conv.id) option.selected = true;
      select.append(option);
    }
  }

  private renderEmptyState(): HTMLElement {
    const wrap = h("div", { class: "ops-agent-empty" });
    wrap.append(
      h("h3", { class: "ops-agent-empty-title" }, "Ops Agent"),
      h(
        "ul",
        { class: "ops-agent-capabilities" },
        h(
          "li",
          { class: "ops-agent-can" },
          h("strong", {}, "Can do:"),
          " read-only inspection on nodes in scope.",
        ),
        h(
          "li",
          { class: "ops-agent-cannot" },
          h("strong", {}, "Cannot do:"),
          " mutate, bypass node policy, or approve its own actions.",
        ),
      ),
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

      // 3. Active granular status indicator
      const isWorking = !isTerminalRunStatus(run.status) && run.status !== "waiting_approval";
      if (isWorking) {
        const queuedLong = run.status === "queued" && Date.now() - run.createdAt >= 15_000;
        const cancelQueuedBtn = h(
          "button",
          {
            type: "button",
            class: `btn btn-danger btn-sm ops-queued-cancel${queuedLong ? "" : " hidden"}`,
          },
          "Cancel",
        );
        cancelQueuedBtn.addEventListener("click", () => void this.handleCancel());
        turn.append(
          h(
            "div",
            { class: "ops-working-indicator", dataset: { phaseRun: run.id } },
            h("span", { class: "ops-working-dot", ariaHidden: true }),
            h("span", { class: "ops-working-text" }, this.describeRunPhase(run)),
            cancelQueuedBtn,
          ),
        );
      }

      // 4. Single assistant reply bubble with sanitized markdown + View raw toggle
      const streamingText = this.runPhases.get(run.id)?.streamingText;
      const replyText = extractAssistantReplyText(run, steps) ?? (isWorking && streamingText ? streamingText : null);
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
        h("span", {}, run.model || "-"),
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
    const dataObj =
      outObj?.data && typeof outObj.data === "object"
        ? (outObj.data as Record<string, unknown>)
        : outObj;
    const rawOutText = typeof outObj?.output === "string" ? outObj.output : "";
    const availStatus =
      dataObj &&
      (dataObj.available === false ||
        dataObj.status === "not_installed" ||
        dataObj.status === "not_permitted")
        ? String(dataObj.status ?? "not_available")
        : rawOutText.includes('"status": "not_installed"') || rawOutText.includes('"status":"not_installed"')
          ? "not_installed"
          : rawOutText.includes('"status": "not_permitted"') || rawOutText.includes('"status":"not_permitted"')
            ? "not_permitted"
            : null;
    const statusLabel = availStatus ? "not available" : step.status === "completed" ? "ok" : step.status;
    const statusClass = availStatus ? "ops-pill--muted" : `ops-pill--${step.status}`;
    const toolName = step.tool || step.stepType;

    const summary = h(
      "summary",
      { class: "ops-tool-summary" },
      h("span", { class: "ops-tool-name" }, toolName),
      nodeLabel ? h("span", { class: "ops-node-badge" }, this.nodeLabel(nodeLabel)) : null,
      h("span", { class: `ops-pill ${statusClass}` }, statusLabel),
      availStatus && typeof dataObj?.reason === "string"
        ? h("span", { class: "ops-muted" }, dataObj.reason)
        : null,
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
      const compact = this.usagePill.classList.contains("ops-usage-meter--compact");
      this.usagePill.textContent = compact ? formatUsageChip(this.usageReport) : formatted.text;
      this.usagePill.title = formatted.title;
    } catch {
      // keep existing badge on transient errors
    }
  }
}

/** Short token/cost chip for the drawer, where horizontal room is tight. */
export function formatUsageChip(report: OpsUsageReport): string {
  const { today, budgets } = report;
  const tokCap = budgets.perDayTokens > 0 ? `/${compactNumber(budgets.perDayTokens)}` : "";
  return `${compactNumber(today.totalTokens)}${tokCap} tok · $${today.costUsd.toFixed(2)}`;
}

function compactNumber(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n % 1_000_000 === 0 ? 0 : 1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n % 1_000 === 0 ? 0 : 1)}k`;
  return String(n);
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
