import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import path from "node:path";
import type { JSDOM as JSDOMType } from "jsdom";
const require = createRequire(path.join(process.cwd(), "package.json"));
const { JSDOM } = require("jsdom") as typeof import("jsdom");
import { renderSafeMarkdown } from "../src/apps/ops/markdown";
import { createApprovalCard } from "../src/apps/ops/approval-card";
import {
  agentApp,
  autoConversationTitle,
  formatUsageMeter,
  OpsAgentView,
} from "../src/apps/agent";
import type { AppContext } from "../src/core/app";
import type { ApiClient } from "../src/core/api";

function withDom<T>(fn: (dom: JSDOMType) => Promise<T> | T): Promise<T> {
  const dom = new JSDOM("<!doctype html><html><body><div id='root'></div></body></html>", {
    url: "https://astermon.local/",
  });
  const keys = [
    "window",
    "document",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLSelectElement",
    "HTMLTextAreaElement",
    "HTMLButtonElement",
    "HTMLFormElement",
    "HTMLOptionElement",
    "HTMLOptGroupElement",
    "HTMLAnchorElement",
    "Node",
    "Event",
    "KeyboardEvent",
    "EventSource",
  ] as const;
  const prev: Record<string, unknown> = {};
  for (const k of keys) {
    prev[k] = (globalThis as Record<string, unknown>)[k];
  }
  const win = dom.window as unknown as Record<string, unknown>;
  (globalThis as Record<string, unknown>).window = dom.window;
  (globalThis as Record<string, unknown>).document = dom.window.document;
  (globalThis as Record<string, unknown>).HTMLElement = win.HTMLElement;
  (globalThis as Record<string, unknown>).HTMLInputElement = win.HTMLInputElement;
  (globalThis as Record<string, unknown>).HTMLSelectElement = win.HTMLSelectElement;
  (globalThis as Record<string, unknown>).HTMLTextAreaElement = win.HTMLTextAreaElement;
  (globalThis as Record<string, unknown>).HTMLButtonElement = win.HTMLButtonElement;
  (globalThis as Record<string, unknown>).HTMLFormElement = win.HTMLFormElement;
  (globalThis as Record<string, unknown>).HTMLOptionElement = win.HTMLOptionElement;
  (globalThis as Record<string, unknown>).HTMLOptGroupElement = win.HTMLOptGroupElement;
  (globalThis as Record<string, unknown>).HTMLAnchorElement = win.HTMLAnchorElement;
  (globalThis as Record<string, unknown>).Node = win.Node;
  (globalThis as Record<string, unknown>).Event = win.Event;
  (globalThis as Record<string, unknown>).KeyboardEvent = win.KeyboardEvent;

  class FakeEventSource {
    static instances: FakeEventSource[] = [];
    onmessage: ((ev: unknown) => void) | null = null;
    onerror: ((ev: unknown) => void) | null = null;
    listeners = new Map<string, Array<(ev: unknown) => void>>();
    constructor(public url: string) {
      FakeEventSource.instances.push(this);
    }
    addEventListener(type: string, cb: (ev: unknown) => void) {
      const arr = this.listeners.get(type) ?? [];
      arr.push(cb);
      this.listeners.set(type, arr);
    }
    emit(type: string) {
      for (const cb of this.listeners.get(type) ?? []) cb({});
    }
    close() {}
  }
  (globalThis as Record<string, unknown>).EventSource = FakeEventSource;

  return Promise.resolve()
    .then(() => fn(dom))
    .finally(() => {
      for (const k of keys) {
        if (prev[k] === undefined) delete (globalThis as Record<string, unknown>)[k];
        else (globalThis as Record<string, unknown>)[k] = prev[k];
      }
      dom.window.close();
    });
}

test("renderSafeMarkdown neutralizes scripts, javascript: URLs, event handlers, and remote images", async () => {
  await withDom((dom) => {
    const hostile = [
      "# Status Report",
      "",
      "<script>alert('xss')</script>",
      "",
      "<img src=\"https://evil.example/beacon.png\" onerror=\"alert(1)\">",
      "",
      "![remote](https://evil.example/pixel.gif)",
      "[bad js](javascript:alert(1))",
      "[bad case](JaVaScRiPt:alert(2))",
      "[bad data](data:text/html,<script>alert(3)</script>)",
      "",
      "<a href=\"https://docs.example.com/raw\" onclick=\"steal()\" style=\"color:red\">Raw</a>",
      "",
      "[Docs](https://docs.example.com/guide)",
      "",
      "| Unit | State |",
      "| --- | --- |",
      "| nginx | active |",
      "",
      "```bash",
      "systemctl status nginx",
      "```",
    ].join("\n");

    const el = renderSafeMarkdown(hostile, dom.window.document, dom.window as unknown as Window);
    const html = el.innerHTML;

    assert.equal(el.querySelectorAll("script").length, 0);
    assert.equal(el.querySelectorAll("img").length, 0);
    assert.equal(html.toLowerCase().includes("javascript:"), false);
    assert.equal(html.toLowerCase().includes("onerror"), false);
    assert.equal(html.toLowerCase().includes("onclick"), false);
    assert.equal(html.toLowerCase().includes("beacon.png"), false);
    assert.equal(html.toLowerCase().includes("pixel.gif"), false);

    const links = Array.from(el.querySelectorAll("a"));
    const safeLink = links.find((a) => a.textContent === "Docs");
    assert.ok(safeLink, `expected safe https link to remain; html=${html}`);
    assert.equal(safeLink.getAttribute("href"), "https://docs.example.com/guide");
    assert.equal(safeLink.getAttribute("target"), "_blank");
    assert.equal(safeLink.getAttribute("rel"), "noopener noreferrer");
    assert.equal(safeLink.getAttribute("style"), null);

    // Disallowed links had href stripped
    const jsLinks = links.filter((a) => a.textContent?.startsWith("bad "));
    for (const bad of jsLinks) {
      assert.equal(bad.getAttribute("href"), null);
    }

    assert.equal(el.querySelectorAll("table").length, 1);
    assert.equal(el.querySelectorAll("pre code").length, 1);
    assert.equal(el.querySelectorAll("button.ops-md-copy").length, 1);
  });
});

test("Ops Agent is single-instance and formats conversation titles and usage meter", () => {
  assert.equal(agentApp.singleton, true);
  assert.equal(autoConversationTitle("  Check   failed   units on node_1  "), "Check failed units on node_1");
  assert.equal(
    formatUsageMeter({
      budgets: { perRunTokens: 100000, perDayTokens: 1000000, perRunCostUsd: 1, perDayCostUsd: 10 },
      today: { inputTokens: 4000, outputTokens: 623, totalTokens: 4623, costUsd: 0.0007, runs: 1 },
    }).text,
    "Today: 4,623/1,000,000 tok · $0.0007/$10.00",
  );
});

test("OpsAgentView refreshes usage meter after run completion and on window focus, avoids duplicate empty chats, and renders single reply + tool row + retry", async () => {
  await withDom(async (dom) => {
    const root = dom.window.document.getElementById("root")!;
    let usageCall = 0;
    let createConvCalls = 0;
    const postedRuns: Array<Record<string, unknown>> = [];

    const conv = {
      id: "conv_1",
      userId: 1,
      title: "New Ops Chat",
      scopeMode: "all",
      scopeNodeIds: ["node_1"],
      createdAt: 1000,
      updatedAt: Date.now(),
    };

    const runCompleted = {
      id: "run_1",
      userId: 1,
      conversationId: "conv_1",
      nodeId: "node_1",
      prompt: "Check nginx status",
      promptVersion: "v1",
      status: "completed",
      model: "deepseek-v4.1-flash",
      inputTokens: 4000,
      outputTokens: 623,
      costUsd: 0.0007,
      activeMs: 1400,
      pausedAt: null,
      finalSummary: "nginx is **active**.",
      error: null,
      createdAt: 1000,
      startedAt: 1100,
      finishedAt: 2500,
    };

    const runFailed = {
      ...runCompleted,
      id: "run_2",
      prompt: "Run failing check",
      status: "failed",
      finalSummary: null,
      error: "sidecar_stalled",
    };

    let currentRun = { ...runCompleted, status: "running", finalSummary: null, inputTokens: 0, outputTokens: 0, costUsd: 0 };

    const api = {
      async get<T>(url: string): Promise<T> {
        if (url === "/api/ops/nodes") {
          return {
            items: [{ id: "node_1", label: "web-01", status: "online", online: true, agentVersion: "0.10.0", supportedTools: [], lastSeenAt: null, createdAt: 1, revokedAt: null }],
          } as unknown as T;
        }
        if (url === "/api/ops/conversations") {
          return { items: [conv] } as unknown as T;
        }
        if (url === "/api/ops/conversations/conv_1") {
          return { conversation: conv, runs: [] } as unknown as T;
        }
        if (url === "/api/ops/usage") {
          usageCall += 1;
          const today =
            usageCall === 1
              ? { inputTokens: 0, outputTokens: 0, totalTokens: 0, costUsd: 0, runs: 0 }
              : { inputTokens: 4000, outputTokens: 623, totalTokens: 4623, costUsd: 0.0007, runs: 1 };
          return {
            usage: {
              budgets: { perRunTokens: 100000, perDayTokens: 1000000, perRunCostUsd: 1, perDayCostUsd: 10 },
              today,
            },
          } as unknown as T;
        }
        if (url === "/api/ops/runs/run_1") {
          return {
            run: currentRun,
            steps: [
              { id: 1, runId: "run_1", seq: 1, stepType: "tool_read", tool: "service_status", args: { unit: "nginx" }, output: { active: true }, approvalId: null, status: "completed", createdAt: 1500 },
              { id: 2, runId: "run_1", seq: 2, stepType: "assistant", tool: null, args: null, output: "nginx is **active**.", approvalId: null, status: "completed", createdAt: 2000 },
            ],
            approvals: [],
          } as unknown as T;
        }
        throw new Error(`Unexpected GET ${url}`);
      },
      async post<T>(url: string, body?: unknown): Promise<T> {
        if (url === "/api/ops/conversations") {
          createConvCalls += 1;
          return { conversation: conv } as unknown as T;
        }
        if (url === "/api/ops/runs") {
          postedRuns.push(body as Record<string, unknown>);
          return { run: currentRun } as unknown as T;
        }
        throw new Error(`Unexpected POST ${url}`);
      },
      async patch<T>(_url: string, _body?: unknown): Promise<T> {
        return { conversation: conv } as unknown as T;
      },
    } as unknown as ApiClient;

    const ctx = {
      api,
      root,
      onReopen() {},
    } as unknown as AppContext;

    const view = new OpsAgentView(ctx);
    view.mount();
    await new Promise((r) => setTimeout(r, 20));

    // Initial usage meter is 0
    assert.match(root.querySelector(".ops-usage-meter")?.textContent ?? "", /Today: 0\/1,000,000 tok/);

    // Clicking "+ New chat" when current chat is empty does not create a duplicate
    const newChatBtn = root.querySelector(".ops-new-chat-btn") as HTMLButtonElement;
    newChatBtn.click();
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(createConvCalls, 0);

    // Send a prompt via composer
    const ta = root.querySelector(".ops-composer-input") as HTMLTextAreaElement;
    ta.value = "Check nginx status";
    (root.querySelector(".ops-composer-bar") as HTMLFormElement).dispatchEvent(new dom.window.Event("submit", { cancelable: true }));
    await new Promise((r) => setTimeout(r, 20));

    // Simulate SSE completion event -> usage meter must update automatically
    currentRun = runCompleted;
    const esInstances = (globalThis as unknown as { EventSource: { instances: Array<{ emit: (t: string) => void }> } }).EventSource.instances;
    esInstances[esInstances.length - 1]!.emit("ops.run");
    await new Promise((r) => setTimeout(r, 30));

    assert.match(root.querySelector(".ops-usage-meter")?.textContent ?? "", /Today: 4,623\/1,000,000 tok · \$0\.0007\/\$10\.00/);

    // Single assistant reply bubble, collapsible tool row, separated footer
    assert.equal(root.querySelectorAll(".ops-bubble--assistant").length, 1);
    assert.equal(root.querySelectorAll("details.ops-tool-row").length, 1);
    assert.equal(root.querySelectorAll(".ops-raw-toggle").length, 1);
    const footerText = root.querySelector(".ops-msg-footer")?.textContent ?? "";
    assert.ok(footerText.includes("completed") && footerText.includes("deepseek-v4.1-flash") && !footerText.includes("completeddeepseek"));

    // Window focus triggers usage refresh
    const callsBeforeFocus = usageCall;
    dom.window.dispatchEvent(new dom.window.Event("focus"));
    await new Promise((r) => setTimeout(r, 15));
    assert.ok(usageCall > callsBeforeFocus);

    // Error row with Retry button
    (view as unknown as { bundles: unknown[] }).bundles = [{ run: runFailed, steps: [], approvals: [] }];
    (view as unknown as { render: () => void }).render();
    const retryBtn = root.querySelector(".ops-error-row button") as HTMLButtonElement;
    assert.match(root.querySelector(".ops-error-text")?.textContent ?? "", /sidecar_stalled/);
    retryBtn.click();
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(postedRuns[postedRuns.length - 1]?.prompt, "Run failing check");

    view.destroy();
  });
});

test("createApprovalCard renders parity fields and Approve/Reject actions", async () => {
  await withDom(() => {
    const card = createApprovalCard(
      {
        id: "apr_1",
        runId: "run_1",
        nodeId: "node_1",
        tool: "service_restart",
        toolVersion: 1,
        args: { unit: "nginx.service" },
        actionHash: "abcdef1234567890",
        riskLevel: "high",
        requestedBy: 1,
        requestedByUsername: "willtanoe",
        status: "pending",
        decidedBy: null,
        decisionReason: null,
        createdAt: 1000,
        expiresAt: Date.now() + 60_000,
        decidedAt: null,
        consumedAt: null,
      },
      {
        nodeLabel: "web-01",
        inline: true,
        onApprove: async () => {},
        onReject: async () => {},
      },
    );
    assert.ok(card.classList.contains("ops-inline-approval"));
    assert.match(card.textContent ?? "", /web-01/);
    assert.match(card.textContent ?? "", /service_restart/);
    assert.match(card.textContent ?? "", /high risk/);
    assert.equal(card.querySelectorAll("button").length, 2);
  });
});

test("createApprovalCard renders node, current/target version, arch, and sha256 for node.self_update", async () => {
  await withDom(() => {
    const sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const card = createApprovalCard(
      {
        id: "apr_upd_1",
        runId: null,
        nodeId: "node_upd_1",
        tool: "node.self_update",
        toolVersion: 1,
        args: { version: "0.10.1", sha256: sha },
        actionHash: "deadbeef12345678",
        riskLevel: "high",
        requestedBy: 1,
        requestedByUsername: "willtanoe",
        status: "pending",
        decidedBy: null,
        decisionReason: null,
        createdAt: 1000,
        expiresAt: Date.now() + 60_000,
        decidedAt: null,
        consumedAt: null,
      },
      {
        nodeLabel: "prod-node-01",
        currentVersion: "0.10.0",
        arch: "x86_64",
        onApprove: async () => {},
        onReject: async () => {},
      },
    );
    const txt = card.textContent ?? "";
    assert.match(txt, /Node: prod-node-01/);
    assert.match(txt, /Current: 0\.10\.0 -> Target: 0\.10\.1/);
    assert.match(txt, /Arch: x86_64/);
    assert.match(txt, new RegExp(`SHA-256: ${sha}`));
  });
});
