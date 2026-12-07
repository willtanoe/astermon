import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import {
  decideApproval,
  formatArgsSummary,
  formatCountdown,
  isTerminalRunStatus,
  listOpsAudit,
  shortHash,
} from "../src/apps/ops/api";
import { enableApprovalPushAlerts, urlBase64ToUint8Array } from "../src/apps/ops/push";
import { findApp, isAppAllowed } from "../src/apps/registry";
import type { ApiClient } from "../src/core/api";
import type { Permissions } from "../src/core/types";

test("Ops UI formatting helpers handle hashes, countdowns, args, and terminal states", () => {
  assert.equal(shortHash(null), "—");
  assert.equal(shortHash("abcdef1234567890", 8), "abcdef12…");
  assert.equal(formatCountdown(10_000, 10_000), "Expired");
  assert.equal(formatCountdown(130_000, 10_000), "2m 0s");
  assert.equal(formatCountdown(45_000, 10_000), "35s");
  assert.equal(formatArgsSummary({ unit: "nginx.service" }), '{\n  "unit": "nginx.service"\n}');

  assert.equal(isTerminalRunStatus("completed"), true);
  assert.equal(isTerminalRunStatus("cancelled"), true);
  assert.equal(isTerminalRunStatus("running"), false);
  assert.equal(isTerminalRunStatus("waiting_approval"), false);
});

test("Ops Hub apps are registered and respect permission gating", () => {
  for (const id of ["agent", "approvals", "fleet", "audit"]) {
    assert.ok(findApp(id), `expected app '${id}' in registry`);
  }

  const deniedPerms: Permissions = {
    apps: {
      agent: { allowed: false, readOnly: false },
      approvals: { allowed: true, readOnly: false },
      fleet: { allowed: false, readOnly: false },
      audit: { allowed: true, readOnly: true },
    },
  };

  assert.equal(isAppAllowed("agent", deniedPerms, false), false);
  assert.equal(isAppAllowed("approvals", deniedPerms, false), true);
  assert.equal(isAppAllowed("fleet", deniedPerms, false), false);
  assert.equal(isAppAllowed("audit", deniedPerms, false), true);
  assert.equal(isAppAllowed("agent", deniedPerms, true), true);
});

test("Ops API client builds audit query filters and approval decision payloads", async () => {
  const calls: Array<{ method: string; url: string; body?: unknown }> = [];
  const fakeApi = {
    async get<T>(url: string): Promise<T> {
      calls.push({ method: "GET", url });
      return { items: [] } as unknown as T;
    },
    async post<T>(url: string, body?: unknown): Promise<T> {
      calls.push({ method: "POST", url, body });
      return { status: "consumed" } as unknown as T;
    },
  } as unknown as ApiClient;

  await listOpsAudit(fakeApi, { nodeId: "node_1", tool: "service_status", eventType: "tool_read" });
  assert.equal(calls[0]?.url, "/api/ops/audit?nodeId=node_1&tool=service_status&eventType=tool_read");

  await decideApproval(fakeApi, "apr_1", "approve", "ok", "secret-pw");
  assert.equal(calls[1]?.url, "/api/ops/approvals/apr_1/decision");
  assert.deepEqual(calls[1]?.body, { decision: "approve", reason: "ok", password: "secret-pw" });
});

test("Web Push helper decodes VAPID keys and subscribes via PushManager", async () => {
  const bytes = urlBase64ToUint8Array("AQIDBA");
  assert.deepEqual(Array.from(bytes), [1, 2, 3, 4]);

  const posted: Array<{ url: string; body: unknown }> = [];
  const fakeApi = {
    async get<T>(): Promise<T> {
      return { configured: true, publicKey: "AQIDBA" } as unknown as T;
    },
    async post<T>(url: string, body?: unknown): Promise<T> {
      posted.push({ url, body });
      return {} as T;
    },
  } as unknown as ApiClient;

  const origWindow = (globalThis as Record<string, unknown>).window;
  const origNav = (globalThis as Record<string, unknown>).navigator;
  const origNotif = (globalThis as Record<string, unknown>).Notification;
  try {
    (globalThis as Record<string, unknown>).window = { atob: (s: string) => Buffer.from(s, "base64").toString("binary") };
    (globalThis as Record<string, unknown>).Notification = { requestPermission: async () => "granted" };
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      value: {
        serviceWorker: {
          ready: Promise.resolve({
            pushManager: {
              subscribe: async () => ({
                toJSON: () => ({
                  endpoint: "https://push.example/123",
                  keys: { p256dh: "pk", auth: "ak" },
                }),
              }),
            },
          }),
        },
      },
    });

    const msg = await enableApprovalPushAlerts(fakeApi);
    assert.match(msg, /Background Web Push alerts enabled/);
    assert.equal(posted.length, 1);
    assert.equal(posted[0]?.url, "/api/ops/push/subscribe");
  } finally {
    if (origWindow === undefined) delete (globalThis as Record<string, unknown>).window;
    else (globalThis as Record<string, unknown>).window = origWindow;
    if (origNav === undefined) delete (globalThis as Record<string, unknown>).navigator;
    else Object.defineProperty(globalThis, "navigator", { configurable: true, value: origNav });
    if (origNotif === undefined) delete (globalThis as Record<string, unknown>).Notification;
    else (globalThis as Record<string, unknown>).Notification = origNotif;
  }
});

test("Ask AI dead UI and ask-ai.ts module are completely removed", () => {
  const root = path.resolve(process.cwd(), "src");
  assert.equal(fs.existsSync(path.join(root, "core", "ask-ai.ts")), false);
  const logsSrc = fs.readFileSync(path.join(root, "apps", "logs", "index.ts"), "utf8");
  const monSrc = fs.readFileSync(path.join(root, "apps", "monitor", "index.ts"), "utf8");
  assert.equal(logsSrc.includes("askAi"), false);
  assert.equal(monSrc.includes("askAi"), false);
});

test("Agent app is enabled by default in registry and gated by installed/allowed flags", async () => {
  const { isAppAllowed, appsForPermissions } = await import("../src/apps/registry.ts");
  const permsAllowed = {
    apps: {
      agent: { allowed: true, readOnly: false, label: "AI Agent", installed: true },
    },
    groups: [],
  };
  assert.equal(isAppAllowed("agent", permsAllowed, false), true);
  assert.equal(appsForPermissions(permsAllowed, false).some((a) => a.id === "agent"), true);

  const permsDisabled = {
    apps: {
      agent: { allowed: false, readOnly: false, label: "AI Agent", installed: false },
    },
    groups: [],
  };
  assert.equal(isAppAllowed("agent", permsDisabled, true), false);
});

test("Control Panel Components handles /api/system/info without optional storage field", () => {
  const compSrc = fs.readFileSync(
    path.resolve(process.cwd(), "src", "apps", "controlpanel", "components.ts"),
    "utf8",
  );
  assert.equal(compSrc.includes('diskRow("Storage disk"'), false);
  assert.equal(compSrc.includes("if (!disk || !disk.available)"), true);
});

test("Fleet service grouping, sorting, and graceful metric absence", async () => {
  const {
    classifyServiceCategory,
    sortServicesForDisplay,
    groupServicesByCategory,
    formatOptionalMetric,
  } = await import("../src/apps/fleet/status.ts");

  assert.equal(
    classifyServiceCategory({ name: "nginx.service", load: "loaded", active: "failed", sub: "failed", description: "" }),
    "App & Web",
  );
  assert.equal(
    classifyServiceCategory({
      name: "my-custom.service",
      load: "loaded",
      active: "active",
      sub: "running",
      fragmentPath: "/etc/systemd/system/my-custom.service",
      description: "",
    }),
    "App & Web",
  );
  assert.equal(
    classifyServiceCategory({ name: "postgresql@16.service", load: "loaded", active: "active", sub: "running", description: "" }),
    "Database & Cache",
  );
  assert.equal(
    classifyServiceCategory({ name: "docker.service", load: "loaded", active: "active", sub: "running", description: "" }),
    "Container & VM",
  );
  assert.equal(
    classifyServiceCategory({ name: "firewalld.service", load: "loaded", active: "active", sub: "running", description: "" }),
    "Network & Security",
  );
  assert.equal(
    classifyServiceCategory({ name: "rsyslog.service", load: "loaded", active: "active", sub: "running", description: "" }),
    "Monitoring & Log",
  );
  assert.equal(
    classifyServiceCategory({ name: "dbus.service", load: "loaded", active: "active", sub: "running", description: "" }),
    "System & Core",
  );

  const sample = [
    { name: "dbus.service", load: "loaded", active: "active", sub: "running", description: "D-Bus" },
    { name: "nginx.service", load: "loaded", active: "failed", sub: "failed", description: "Nginx" },
    { name: "astermon-hub.service", load: "loaded", active: "active", sub: "running", description: "Hub" },
    { name: "redis.service", load: "loaded", active: "active", sub: "running", description: "Redis" },
  ];
  const sorted = sortServicesForDisplay(sample);
  // Failed nginx.service stays in App & Web (before active astermon-hub.service), followed by Database & Cache, then System & Core
  assert.deepEqual(
    sorted.map((s) => s.name),
    ["nginx.service", "astermon-hub.service", "redis.service", "dbus.service"],
  );

  const byCat = groupServicesByCategory(sample, "category");
  assert.deepEqual(
    byCat.failed.map((s) => s.name),
    ["nginx.service"],
  );
  assert.deepEqual(
    byCat.groups.map((g) => g.category),
    ["App & Web", "Database & Cache", "System & Core"],
  );

  const byName = groupServicesByCategory(sample, "name");
  assert.deepEqual(
    byName.groups[0].items.map((s) => s.name),
    ["astermon-hub.service", "dbus.service", "nginx.service", "redis.service"],
  );

  assert.equal(formatOptionalMetric(null, "%"), "");
  assert.equal(formatOptionalMetric(undefined, "%"), "");
  assert.equal(formatOptionalMetric(42.34, "%"), "42.3%");
});
