// Ops Agent window (C1): node picker, prompt box, live SSE step stream, cancel, history, reconnect/resume.

import { ApiError } from "../../core/api";
import type { AppContext, AppDefinition } from "../../core/app";
import { clear, h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import {
  cancelOpsRun,
  formatArgsSummary,
  getRunDetail,
  isTerminalRunStatus,
  listOpsNodes,
  listRuns,
  startOpsRun,
  type OpsNode,
  type OpsRun,
  type OpsStep,
} from "../ops/api";

class OpsAgentView {
  private nodes: OpsNode[] = [];
  private runs: OpsRun[] = [];
  private activeRun: OpsRun | null = null;
  private steps: OpsStep[] = [];
  private sse: EventSource | null = null;
  private loading = true;
  private errorMsg: string | null = null;
  private forbidden = false;
  private destroyed = false;

  private nodeSelect!: HTMLSelectElement;
  private promptInput!: HTMLTextAreaElement;
  private submitBtn!: HTMLButtonElement;
  private cancelBtn!: HTMLButtonElement;
  private historyList!: HTMLElement;
  private streamPane!: HTMLElement;
  private statusBanner!: HTMLElement;

  constructor(private readonly ctx: AppContext) {}

  mount(): void {
    const root = this.ctx.root;
    root.classList.add("ops-app", "ops-agent-app");

    const header = h("div", { class: "ops-toolbar" });
    this.nodeSelect = h("select", {
      class: "ops-select",
      ariaLabel: "Target node",
    });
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

    header.append(
      h("label", { class: "ops-field-label" }, "Node:"),
      this.nodeSelect,
      refreshBtn,
      this.cancelBtn,
    );

    const composer = h("form", { class: "ops-composer" });
    this.promptInput = h("textarea", {
      class: "ops-textarea",
      placeholder: "Ask the Ops Agent to inspect or remediate the selected node…",
      ariaLabel: "Ops Agent prompt",
    });
    this.promptInput.rows = 3;
    this.submitBtn = h(
      "button",
      { class: "btn btn-primary", type: "submit" },
      "Run Agent",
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
    const sidebar = h("aside", { class: "ops-sidebar", ariaLabel: "Run history" });
    sidebar.append(h("div", { class: "ops-section-title" }, "Recent Runs"));
    this.historyList = h("div", { class: "ops-list" });
    sidebar.append(this.historyList);

    this.streamPane = h("section", { class: "ops-stream", ariaLive: "polite" });
    body.append(sidebar, this.streamPane);

    root.append(header, this.statusBanner, composer, body);
    void this.loadInitial();
  }

  destroy(): void {
    this.destroyed = true;
    this.closeSse();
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
      const [nodes, runs] = await Promise.all([
        listOpsNodes(this.ctx.api),
        listRuns(this.ctx.api),
      ]);
      if (this.destroyed) return;
      this.nodes = nodes;
      this.runs = runs;
      this.loading = false;
      this.renderNodes();
      this.renderHistory();
      const firstRun = runs[0];
      if (!this.activeRun && firstRun) {
        await this.selectRun(firstRun.id);
      } else {
        this.renderStream();
      }
    } catch (err) {
      if (this.destroyed) return;
      this.loading = false;
      if (err instanceof ApiError && err.status === 403) {
        this.forbidden = true;
      } else {
        this.errorMsg = err instanceof Error ? err.message : "Failed to load Ops Agent";
      }
      this.render();
    }
  }

  private renderNodes(): void {
    const prev = this.nodeSelect.value;
    clear(this.nodeSelect);
    if (this.nodes.length === 0) {
      this.nodeSelect.append(h("option", { value: "" }, "No nodes enrolled"));
      this.submitBtn.disabled = true;
      return;
    }
    for (const n of this.nodes) {
      const state = n.status === "revoked" ? "revoked" : n.online ? "online" : "offline";
      const opt = h("option", { value: n.id }, `${n.label} (${state})`);
      if (!n.online || n.status === "revoked") {
        opt.disabled = true;
      }
      this.nodeSelect.append(opt);
    }
    if (prev && this.nodes.some((n) => n.id === prev && n.online)) {
      this.nodeSelect.value = prev;
    } else {
      const firstOnline = this.nodes.find((n) => n.online && n.status !== "revoked");
      if (firstOnline) this.nodeSelect.value = firstOnline.id;
    }
    const selected = this.nodes.find((n) => n.id === this.nodeSelect.value);
    this.submitBtn.disabled = !selected || !selected.online;
  }

  private renderHistory(): void {
    clear(this.historyList);
    if (this.runs.length === 0) {
      this.historyList.append(h("div", { class: "ops-empty" }, "No runs yet."));
      return;
    }
    for (const run of this.runs) {
      const item = h(
        "button",
        {
          type: "button",
          class: `ops-list-item${this.activeRun?.id === run.id ? " is-active" : ""}`,
        },
        h(
          "div",
          { class: "ops-item-top" },
          h("span", { class: `ops-pill ops-pill--${run.status}` }, run.status),
          h("span", { class: "ops-muted" }, formatDateTime(run.createdAt)),
        ),
        h("div", { class: "ops-item-title" }, run.prompt.slice(0, 72)),
      );
      item.addEventListener("click", () => void this.selectRun(run.id));
      this.historyList.append(item);
    }
  }

  private async selectRun(runId: string): Promise<void> {
    this.closeSse();
    try {
      const detail = await getRunDetail(this.ctx.api, runId);
      if (this.destroyed) return;
      this.activeRun = detail.run;
      this.steps = detail.steps;
      this.renderHistory();
      this.renderStream();
      if (!isTerminalRunStatus(detail.run.status)) {
        this.connectSse(runId);
      }
    } catch (err) {
      this.ctx.toast.error(err instanceof Error ? err.message : "Failed to load run");
    }
  }

  private connectSse(runId: string): void {
    this.closeSse();
    const es = new EventSource(`/api/ops/runs/${encodeURIComponent(runId)}/events`);
    this.sse = es;

    const refresh = () => {
      void getRunDetail(this.ctx.api, runId).then((detail) => {
        if (this.destroyed || this.activeRun?.id !== runId) return;
        this.activeRun = detail.run;
        this.steps = detail.steps;
        this.renderHistory();
        this.renderStream();
        if (isTerminalRunStatus(detail.run.status)) {
          this.closeSse();
        }
      });
    };

    es.addEventListener("snapshot", (ev) => {
      try {
        const data = JSON.parse((ev as MessageEvent).data) as { run: OpsRun; steps: OpsStep[] };
        if (this.activeRun?.id === runId) {
          this.activeRun = data.run;
          this.steps = data.steps;
          this.renderStream();
        }
      } catch {
        // ignore malformed frame
      }
    });

    for (const kind of ["status", "tool_call", "tool_result", "approval_required", "completed", "failed", "cancelled", "timed_out"]) {
      es.addEventListener(kind, () => refresh());
    }

    es.onerror = () => {
      if (this.destroyed) return;
      if (this.activeRun && !isTerminalRunStatus(this.activeRun.status)) {
        this.renderStream();
      } else {
        this.closeSse();
      }
    };
  }

  private async handleStart(): Promise<void> {
    const nodeId = this.nodeSelect.value;
    const prompt = this.promptInput.value.trim();
    if (!nodeId || !prompt) return;
    this.submitBtn.disabled = true;
    try {
      const run = await startOpsRun(this.ctx.api, nodeId, prompt);
      this.promptInput.value = "";
      this.runs = [run, ...this.runs];
      await this.selectRun(run.id);
    } catch (err) {
      this.ctx.toast.error(err instanceof Error ? err.message : "Failed to start run");
    } finally {
      this.renderNodes();
    }
  }

  private async handleCancel(): Promise<void> {
    if (!this.activeRun) return;
    try {
      const updated = await cancelOpsRun(this.ctx.api, this.activeRun.id);
      this.activeRun = updated;
      this.runs = this.runs.map((r) => (r.id === updated.id ? updated : r));
      this.closeSse();
      this.renderHistory();
      this.renderStream();
    } catch (err) {
      this.ctx.toast.error(err instanceof Error ? err.message : "Cancel failed");
    }
  }

  private render(): void {
    if (this.forbidden) {
      this.statusBanner.className = "ops-banner ops-banner--warn";
      this.statusBanner.textContent = "Permission required: you need ops.run access on at least one node.";
      return;
    }
    if (this.errorMsg) {
      this.statusBanner.className = "ops-banner ops-banner--error";
      this.statusBanner.textContent = this.errorMsg;
      return;
    }
    this.statusBanner.className = "ops-banner hidden";
    this.renderStream();
  }

  private renderStream(): void {
    clear(this.streamPane);
    if (this.loading) {
      this.streamPane.append(h("div", { class: "ops-empty" }, "Loading Ops Agent…"));
      return;
    }
    if (!this.activeRun) {
      this.cancelBtn.classList.add("hidden");
      this.streamPane.append(
        h(
          "div",
          { class: "ops-empty" },
          "Select an online node and enter a prompt to start an Ops Agent run.",
        ),
      );
      return;
    }

    const run = this.activeRun;
    if (isTerminalRunStatus(run.status)) {
      this.cancelBtn.classList.add("hidden");
    } else {
      this.cancelBtn.classList.remove("hidden");
    }

    const meta = h(
      "div",
      { class: "ops-run-meta" },
      h("span", { class: `ops-pill ops-pill--${run.status}` }, run.status),
      h("span", { class: "ops-muted" }, `Node: ${run.nodeId}`),
      h("span", { class: "ops-muted" }, `Prompt ${run.promptVersion}`),
      h("span", { class: "ops-muted" }, `Tokens: ${run.inputTokens}/${run.outputTokens}`),
      h("span", { class: "ops-muted" }, `Active: ${Math.round(run.activeMs / 1000)}s`),
    );
    this.streamPane.append(meta);

    if (run.status === "waiting_approval") {
      this.streamPane.append(
        h(
          "div",
          { class: "ops-banner ops-banner--warn" },
          "Run paused waiting for human approval. Open Approvals to decide.",
        ),
      );
    }

    const stepsWrap = h("div", { class: "ops-steps" });
    if (this.steps.length === 0) {
      stepsWrap.append(h("div", { class: "ops-empty" }, "Waiting for agent steps…"));
    } else {
      for (const st of this.steps) {
        const card = h(
          "div",
          { class: `ops-step ops-step--${st.stepType}` },
          h(
            "div",
            { class: "ops-step-head" },
            h("strong", {}, `#${st.seq} ${st.stepType}${st.tool ? ` · ${st.tool}` : ""}`),
            h("span", { class: "ops-muted" }, st.status),
          ),
        );
        if (st.args) {
          card.append(h("pre", { class: "ops-pre" }, formatArgsSummary(st.args)));
        }
        if (st.output) {
          card.append(h("pre", { class: "ops-pre" }, formatArgsSummary(st.output)));
        }
        stepsWrap.append(card);
      }
    }
    this.streamPane.append(stepsWrap);
  }
}

export const agentApp: AppDefinition = {
  id: "agent",
  name: "Ops Agent",
  description: "Run the AI Ops Agent against enrolled nodes with live streaming and approval pauses.",
  icon: "sparkle",
  defaultSize: { w: 880, h: 580 },
  minSize: { w: 520, h: 400 },
  mount(ctx) {
    const view = new OpsAgentView(ctx);
    view.mount();
    return { destroy: () => view.destroy() };
  },
};
