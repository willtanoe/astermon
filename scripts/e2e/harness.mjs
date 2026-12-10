// Shared Playwright E2E harness for independent area suites.
// Provides isolated hub/node/mock-LLM fixtures, named-state waiting, rich timeout diagnostics,
// and failure screenshot + Playwright trace artifact capture.

import { makeSystemctlShim, nodeEnvWithShim } from "./hermetic.mjs";

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(path.join(process.cwd(), "package.json"));
const { chromium } = require("playwright");

export const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
export const HUB_BIN =
  process.env.ASTERMON_BIN ||
  (fs.existsSync(path.join(ROOT, "target/release/astermon-hub"))
    ? path.join(ROOT, "target/release/astermon-hub")
    : path.join(ROOT, "target/debug/astermon-hub"));
export const NODE_BIN =
  process.env.ASTERMON_NODE_BIN ||
  (fs.existsSync(path.join(ROOT, "target/release/astermon-node"))
    ? path.join(ROOT, "target/release/astermon-node")
    : path.join(ROOT, "target/debug/astermon-node"));
export const ARTIFACTS_DIR =
  process.env.PLAYWRIGHT_ARTIFACTS_DIR || "/tmp/astermon-playwright-artifacts";

export function freePort() {
  return new Promise((resolve, reject) => {
    const s = net.createServer();
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
    s.on("error", reject);
  });
}

export async function waitForHealth(baseUrl, timeoutMs = 20000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`${baseUrl}/healthz`);
      if (r.ok) return;
    } catch {
      // retry until healthy
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Hub did not become healthy at ${baseUrl} within ${timeoutMs}ms`);
}

function writeMockOpencode(binPath) {
  const script = `#!/usr/bin/env node
const fs = require("node:fs");
if (process.argv.includes("--version")) {
  console.log("opencode v2.4.3");
  process.exit(0);
}
const cfgPath = process.env.OPENCODE_CONFIG;
const cfg = JSON.parse(fs.readFileSync(cfgPath, "utf8"));
const mcpUrl = cfg.mcp["astermon-tools"].url;
const mcpAuth = cfg.mcp["astermon-tools"].headers.Authorization;
const llmBase = cfg.provider["astermon-local"].options.baseURL;
const llmKey = cfg.provider["astermon-local"].options.apiKey;
const prompt = process.argv[process.argv.length - 1] || "";

async function mcpCall(method, params, id) {
  const res = await fetch(mcpUrl, {
    method: "POST",
    headers: { "Content-Type": "application/json", Authorization: mcpAuth },
    body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
  });
  return res.json();
}

(async () => {
  await fetch(llmBase + "/chat/completions", {
    method: "POST",
    headers: { "Content-Type": "application/json", Authorization: "Bearer " + llmKey },
    body: JSON.stringify({ model: "deepseek-chat", messages: [{ role: "user", content: prompt }], stream: false }),
  });

  await mcpCall("tools/list", {}, 1);
  const firstNodeMatch = prompt.match(/node_id:\\s*([A-Za-z0-9_:-]+)/);
  const nodeId = firstNodeMatch ? firstNodeMatch[1] : undefined;

  let summary = "Node **web-01** is healthy.";
  if (prompt.includes("MUTATE_APPROVE")) {
    const callRes = await mcpCall("tools/call", {
      name: "service_restart",
      arguments: { ...(nodeId ? { node_id: nodeId } : {}), unit: "nginx.service" },
    }, 2);
    summary = "Restarted nginx.service: " + JSON.stringify(callRes.result || {});
  } else if (prompt.includes("XSS_PAYLOAD")) {
    await mcpCall("tools/call", { name: "node_overview", arguments: nodeId ? { node_id: nodeId } : {} }, 2);
    summary = [
      "Status check:",
      "",
      "<script>window.__xss = 1;</script>",
      "",
      "<img src=\\"https://evil.example/pixel.png\\" onerror=\\"window.__xss=2\\">",
      "",
      "[bad](javascript:alert(1))",
      "",
      "[safe](https://example.com)",
    ].join("\\n");
  } else if (prompt.includes("NOT_INSTALLED")) {
    await mcpCall("tools/call", { name: "fail2ban_status", arguments: nodeId ? { node_id: nodeId } : {} }, 2);
    summary = "fail2ban is not installed on this node.";
  } else {
    await mcpCall("tools/call", { name: "node_overview", arguments: nodeId ? { node_id: nodeId } : {} }, 2);
  }

  console.log(JSON.stringify({ type: "step_start", part: { type: "step-start" } }));
  console.log(JSON.stringify({ type: "text", part: { type: "text", text: summary } }));
  console.log(JSON.stringify({ type: "step_finish", part: { reason: "stop", tokens: { total: 4623 } } }));
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
`;
  fs.writeFileSync(binPath, script, { mode: 0o755 });
}

export async function runSuite(suiteName, opts, testFn) {
  assert.ok(fs.existsSync(HUB_BIN), `missing hub binary: ${HUB_BIN}`);
  assert.ok(fs.existsSync(NODE_BIN), `missing node binary: ${NODE_BIN}`);
  fs.mkdirSync(ARTIFACTS_DIR, { recursive: true });

  const { withNode = true, withLlm = false } = opts || {};
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), `astermon-e2e-${suiteName}-`));
  const dataDir = path.join(tmp, "hub-data");
  const nodeStateDir = path.join(tmp, "node-state");
  const policyPath = path.join(tmp, "policy.toml");
  const mockOcPath = path.join(tmp, "mock-opencode");
  // Hermetic systemctl: the node's service_restart runs the real systemctl
  // against the host, so on a machine without nginx.service the mutated action
  // fails and the ops-agent suite flakes. A fake systemctl on the node's PATH
  // makes the restart deterministic and independent of the host unit set.
  const fakeBinDir = path.join(tmp, "fake-bin");
  const fakeSystemctl = path.join(fakeBinDir, "systemctl");
  // Log every invocation so a suite can prove the shim ran and the host's real
  // systemctl never did.
  const fakeSystemctlLog = path.join(tmp, "fake-systemctl.log");
  makeSystemctlShim(fakeBinDir, fakeSystemctlLog);
  fs.mkdirSync(dataDir, { recursive: true });
  fs.mkdirSync(nodeStateDir, { recursive: true });

  let llmServer = null;
  let llmPort = 0;
  if (withLlm) {
    writeMockOpencode(mockOcPath);
    llmServer = http.createServer((req, res) => {
      let body = "";
      req.on("data", (c) => (body += c));
      req.on("end", () => {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(
          JSON.stringify({
            id: "cmpl_mock",
            object: "chat.completion",
            model: "deepseek-chat",
            choices: [{ index: 0, message: { role: "assistant", content: "ok" }, finish_reason: "stop" }],
            usage: { prompt_tokens: 4000, completion_tokens: 623, total_tokens: 4623 },
          }),
        );
      });
    });
    await new Promise((r) => llmServer.listen(0, "127.0.0.1", r));
    llmPort = llmServer.address().port;
  }

  fs.writeFileSync(
    policyPath,
    [
      'allowed_tools = ["node_overview", "fail2ban_status", "service_restart"]',
      'allowed_units = ["nginx.service"]',
      "sudo_systemctl = false",
      "sudo_firewall = false",
      "",
    ].join("\n"),
  );

  const hubPort = await freePort();
  const baseUrl = `http://127.0.0.1:${hubPort}`;
  const hubEnv = {
    ...process.env,
    ASTERMON_BIND: `127.0.0.1:${hubPort}`,
    ASTERMON_DATA_DIR: dataDir,
    ASTERMON_SETUP_TOKEN_REQUIRED: "false",
    ...(withLlm
      ? {
          ASTERMON_OPENCODE_BIN: mockOcPath,
          ASTERMON_LLM_BASE_URL: `http://127.0.0.1:${llmPort}/v1`,
          ASTERMON_LLM_API_KEY: "sk-mock-e2e-test-only",
          ASTERMON_LLM_MODEL: "deepseek-chat",
        }
      : {}),
  };

  let hubProc = spawn(HUB_BIN, ["serve"], { env: hubEnv, stdio: ["ignore", "pipe", "pipe"] });
  let hubLog = "";
  hubProc.stdout.on("data", (d) => (hubLog += d.toString()));
  hubProc.stderr.on("data", (d) => (hubLog += d.toString()));
  let nodeProc = null;
  let browser = null;
  let context = null;
  let page = null;
  let traceSaved = false;

  const consoleMessages = [];
  const failedRequests = [];
  const pushConsole = (entry) => {
    consoleMessages.push(entry);
    if (consoleMessages.length > 20) consoleMessages.shift();
  };

  async function captureFailureArtifacts(containerSelector = "body") {
    const screenshotPath = path.join(ARTIFACTS_DIR, `${suiteName}-failure.png`);
    const tracePath = path.join(ARTIFACTS_DIR, `${suiteName}-trace.zip`);
    let domSnapshot = "<unavailable>";
    let containerMetrics = null;
    if (page) {
      const snap = await page
        .evaluate((sel) => {
          const el = document.querySelector(sel) || document.body;
          if (!el) return { html: "<no element>", metrics: null };
          const cs = getComputedStyle(el);
          return {
            html: el.outerHTML.slice(0, 2500),
            metrics: {
              scrollHeight: el.scrollHeight,
              clientHeight: el.clientHeight,
              scrollTop: el.scrollTop,
              overflowY: cs.overflowY,
            },
          };
        }, containerSelector)
        .catch(() => ({ html: "<dom evaluation failed>", metrics: null }));
      domSnapshot = snap.html;
      containerMetrics = snap.metrics;
      await page.screenshot({ path: screenshotPath }).catch(() => {});
    }
    if (context && !traceSaved) {
      traceSaved = true;
      await context.tracing.stop({ path: tracePath }).catch(() => {});
    }
    return { screenshotPath, tracePath, domSnapshot, containerMetrics };
  }

  async function waitForNamedState(stateName, fn, optsWait = {}) {
    const { containerSelector = "body", arg = null, timeoutMs = 10000 } = optsWait;
    try {
      await page.waitForFunction(fn, arg, { timeout: timeoutMs });
    } catch (err) {
      const diag = await captureFailureArtifacts(containerSelector);
      throw new Error(
        [
          `[${suiteName}] Timed out waiting for state "${stateName}" (${timeoutMs}ms): ${err?.message || err}`,
          `Container (${containerSelector}) metrics: ${JSON.stringify(diag.containerMetrics)}`,
          `Container (${containerSelector}) DOM: ${diag.domSnapshot}`,
          `Last 20 console messages: ${JSON.stringify(consoleMessages)}`,
          `Failed network requests: ${JSON.stringify(failedRequests.slice(-20))}`,
          `Artifacts: screenshot=${diag.screenshotPath}, trace=${diag.tracePath}`,
        ].join("\n"),
      );
    }
  }

  try {
    await waitForHealth(baseUrl);

    const setupRes = await fetch(`${baseUrl}/api/setup`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: baseUrl },
      body: JSON.stringify({ username: "pwadmin", password: "Pw-Test-Password-123!" }),
    });
    assert.equal(setupRes.status, 201);
    const cookie = setupRes.headers.get("set-cookie")?.split(";")[0] ?? "";
    const loginRes = await fetch(`${baseUrl}/api/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: baseUrl },
      body: JSON.stringify({ username: "pwadmin", password: "Pw-Test-Password-123!" }),
    });
    const loginCookie = loginRes.headers.get("set-cookie")?.split(";")[0] ?? cookie;
    const loginJson = await loginRes.json();
    const csrf = loginJson.csrfToken;

    let enrolledNodeId = null;
    if (withNode) {
      const tokRes = await fetch(`${baseUrl}/api/ops/enrollment-tokens`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Origin: baseUrl,
          Cookie: loginCookie,
          "X-CSRF-Token": csrf,
        },
        body: JSON.stringify({ label: "web-01" }),
      });
      assert.equal(tokRes.status, 200);
      const { token: enrToken } = await tokRes.json();
      const tokFile = path.join(tmp, "enr.tok");
      fs.writeFileSync(tokFile, enrToken.token ?? enrToken, { mode: 0o600 });

      await new Promise((resolve, reject) => {
        const p = spawn(NODE_BIN, [
          "enroll",
          "--hub-url",
          baseUrl,
          "--token-file",
          tokFile,
          "--state-dir",
          nodeStateDir,
        ]);
        p.on("exit", (code) => (code === 0 ? resolve() : reject(new Error(`enroll exit ${code}`))));
      });
      nodeProc = spawn(NODE_BIN, ["run", "--state-dir", nodeStateDir, "--policy", policyPath], {
        stdio: ["ignore", "pipe", "pipe"],
        env: nodeEnvWithShim(fakeBinDir),
      });

      const deadline = Date.now() + 10000;
      while (Date.now() < deadline) {
        const nr = await fetch(`${baseUrl}/api/ops/nodes`, { headers: { Cookie: loginCookie } });
        const nj = await nr.json();
        const found = nj.items?.find((n) => n.online);
        if (found) {
          enrolledNodeId = found.id;
          break;
        }
        await new Promise((r) => setTimeout(r, 150));
      }
      assert.ok(enrolledNodeId, "mock node web-01 must connect and become online");
    }

    browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
    context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await context.tracing.start({ screenshots: true, snapshots: true });
    page = await context.newPage();
    const cpuThrottle = Number(process.env.PW_CPU_THROTTLE || 0);
    if (cpuThrottle > 1) {
      const cdp = await context.newCDPSession(page);
      await cdp.send("Emulation.setCPUThrottlingRate", { rate: cpuThrottle });
    }

    page.on("pageerror", (err) => pushConsole(`[pageerror] ${err.message}`));
    page.on("console", (msg) => pushConsole(`[${msg.type()}] ${msg.text()}`));
    page.on("requestfailed", (req) => {
      failedRequests.push(`FAILED ${req.method()} ${req.url()} (${req.failure()?.errorText || "unknown"})`);
    });
    page.on("response", (res) => {
      if (res.status() >= 400) {
        failedRequests.push(`${res.status()} ${res.request().method()} ${res.url()}`);
      }
    });

    let navigations = 0;
    page.on("load", () => {
      navigations += 1;
    });

    await page.goto(baseUrl, { waitUntil: "domcontentloaded" });
    await waitForNamedState(
      "login form rendered",
      () => Boolean(document.querySelector('input[name="username"], input[autocomplete="username"]')),
      { containerSelector: "body" },
    );
    await page.fill('input[name="username"], input[autocomplete="username"]', "pwadmin");
    await page.fill('input[type="password"]', "Pw-Test-Password-123!");
    await page.click('button[type="submit"]');
    await waitForNamedState(
      "ops shell and hash router ready",
      () => Boolean(document.querySelector(".ops-shell") && window.astermon?.openApp),
      { containerSelector: "body" },
    );

    const navAfterLogin = navigations;
    const dbPath = path.join(dataDir, "astermon-hub.db");
    const openApp = async (appId, params) => {
      await page.evaluate(
        ([id, p]) => window.astermon.openApp(id, p),
        [appId, params],
      );
    };

    const seedDb = (pyBody) => {
      execFileSync(
        "python3",
        ["-", dbPath],
        {
          input: `import sqlite3, sys, time, hashlib, json\ndb = sqlite3.connect(sys.argv[1], timeout=15.0)\ndb.execute("PRAGMA busy_timeout = 15000")\n${pyBody}\ndb.commit()\n`,
          stdio: ["pipe", "inherit", "inherit"],
        },
      );
    };

    const restartHub = async () => {
      hubProc.kill("SIGTERM");
      await new Promise((r) => hubProc.once("exit", r));
      hubProc = spawn(HUB_BIN, ["serve"], { env: hubEnv, stdio: ["ignore", "pipe", "pipe"] });
      await waitForHealth(baseUrl);
      await page.reload({ waitUntil: "domcontentloaded" });
      await waitForNamedState(
        "ops shell ready after hub restart",
        () => Boolean(document.querySelector(".ops-shell") && window.astermon?.openApp),
        { containerSelector: "body" },
      );
      if (withNode) {
        await waitForNamedState(
          "node online after hub restart",
          async () => {
            const r = await fetch("/api/ops/fleet/summaries");
            if (!r.ok) return false;
            const d = await r.json();
            return Array.isArray(d.items) && d.items.some((n) => n.online === true);
          },
          { containerSelector: ".ops-shell", timeoutMs: 15000 },
        );
      }
    };

    const resizeWindowAndSettle = async (_appSelector, { width, height }) => {
      await page.setViewportSize({ width, height });
      await waitForNamedState(
        `viewport settled at ${width}x${height}`,
        ([w, h]) => {
          if (Math.abs(window.innerWidth - w) > 2 || Math.abs(window.innerHeight - h) > 2) {
            return false;
          }
          const ws = document.querySelector(".ops-workspace");
          if (ws instanceof HTMLElement) {
            const r = ws.getBoundingClientRect();
            if (r.width > w + 2 || r.bottom > h + 2) return false;
          }
          return true;
        },
        { containerSelector: "body", arg: [width, height], timeoutMs: 5000 },
      );
      await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    };

    const wheelOverContainer = async (containerSelector, deltaY, optsWheel = {}) => {
      const { fromBottom = 32, fromLeft = null, avoidNestedSelector = null, requireLast = false, targetChildSelector = null } = optsWheel;
      const target = await page.evaluate(
        ([sel, fb, fl, avoid, useLast, childSel]) => {
          const list = document.querySelectorAll(sel);
          const el = useLast ? list[list.length - 1] : list[0];
          if (!(el instanceof HTMLElement)) return { ok: false, reason: `missing container ${sel}` };
          const r = el.getBoundingClientRect();
          const cs = getComputedStyle(el);
          let px = fl !== null ? r.left + fl : r.left + r.width / 2;
          let py = fb !== null ? r.bottom - fb : r.top + r.height / 2;
          if (childSel) {
            const child = el.querySelector(childSel) || document.querySelector(childSel);
            if (child instanceof HTMLElement) {
              const cr = child.getBoundingClientRect();
              px = cr.left + cr.width / 2;
              py = cr.top + cr.height / 2;
            }
          }
          const hit = document.elementFromPoint(px, py);
          const inContainer = Boolean(hit && el.contains(hit));
          const inAvoid = Boolean(avoid && hit && hit.closest(avoid));
          return {
            ok: inContainer && !inAvoid && el.scrollHeight > el.clientHeight,
            px,
            py,
            scrollHeight: el.scrollHeight,
            clientHeight: el.clientHeight,
            overflowY: cs.overflowY,
            hitTag: hit?.tagName || null,
            hitClass: hit instanceof HTMLElement ? hit.className : null,
            inContainer,
            inAvoid,
          };
        },
        [containerSelector, fromBottom, fromLeft, avoidNestedSelector, requireLast, targetChildSelector],
      );
      assert.ok(
        target.ok,
        `Wheel target precondition failed for ${containerSelector}: ${JSON.stringify(target)}`,
      );
      await page.mouse.move(target.px, target.py);
      await page.mouse.wheel(0, deltaY);
      return target;
    };

    await testFn({
      tmp,
      dataDir,
      dbPath,
      policyPath,
      baseUrl,
      loginCookie,
      csrf,
      enrolledNodeId,
      page,
      context,
      openApp,
      seedDb,
      restartHub,
      waitForNamedState,
      resizeWindowAndSettle,
      wheelOverContainer,
      getHubLog: () => hubLog,
      getNavigations: () => navigations,
      navAfterLogin,
      getFailedRequests: () => failedRequests,
      getFakeSystemctlLog: () =>
        fs.existsSync(fakeSystemctlLog) ? fs.readFileSync(fakeSystemctlLog, "utf8") : "",
    });
  } catch (err) {
    const diag = await captureFailureArtifacts("body");
    console.error(`[e2e:${suiteName}] FAILED:\n${err?.stack || err}`);
    console.error(`[e2e:${suiteName}] Artifacts: ${diag.screenshotPath}, ${diag.tracePath}`);
    console.error(`[e2e:${suiteName}] HUB LOGS TAIL:\n${hubLog.slice(-1500)}`);
    throw err;
  } finally {
    if (context && !traceSaved) {
      await context.tracing.stop().catch(() => {});
    }
    if (browser) await browser.close().catch(() => {});
    if (nodeProc) nodeProc.kill("SIGTERM");
    if (hubProc) hubProc.kill("SIGTERM");
    if (llmServer) llmServer.close();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}
