#!/usr/bin/env node
// End-to-end Playwright browser tests against a real Astermon hub + mock OpenCode + mock node.
// Runs in CI (ubuntu-24.04 with Playwright Chromium). Never requires API keys or secrets.

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(path.join(process.cwd(), "package.json"));
const { chromium } = require("playwright");

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const HUB_BIN =
  process.env.ASTERMON_BIN ||
  (fs.existsSync(path.join(ROOT, "target/release/astermon"))
    ? path.join(ROOT, "target/release/astermon")
    : path.join(ROOT, "target/debug/astermon"));
const NODE_BIN =
  process.env.ASTERMON_NODE_BIN ||
  (fs.existsSync(path.join(ROOT, "target/release/astermon-node"))
    ? path.join(ROOT, "target/release/astermon-node")
    : path.join(ROOT, "target/debug/astermon-node"));

function freePort() {
  return new Promise((resolve, reject) => {
    const s = net.createServer();
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
    s.on("error", reject);
  });
}

async function waitForHealth(baseUrl, timeoutMs = 20000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`${baseUrl}/healthz`);
      if (r.ok) return;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`Hub did not become healthy at ${baseUrl}`);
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

  const list = await mcpCall("tools/list", {}, 1);
  const tools = (list.result && list.result.tools) || [];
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

async function main() {
  assert.ok(fs.existsSync(HUB_BIN), `missing hub binary: ${HUB_BIN}`);
  assert.ok(fs.existsSync(NODE_BIN), `missing node binary: ${NODE_BIN}`);

  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "astermon-pw-"));
  const dataDir = path.join(tmp, "hub-data");
  const nodeStateDir = path.join(tmp, "node-state");
  const policyPath = path.join(tmp, "policy.toml");
  const mockOcPath = path.join(tmp, "mock-opencode");
  fs.mkdirSync(dataDir, { recursive: true });
  fs.mkdirSync(nodeStateDir, { recursive: true });
  writeMockOpencode(mockOcPath);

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

  // Mock OpenAI server returning deterministic usage
  const llmServer = http.createServer((req, res) => {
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
  const llmPort = llmServer.address().port;

  const hubPort = await freePort();
  const baseUrl = `http://127.0.0.1:${hubPort}`;
  const hubEnv = {
    ...process.env,
    ASTERMON_BIND: `127.0.0.1:${hubPort}`,
    ASTERMON_DATA_DIR: dataDir,
    ASTERMON_OPENCODE_BIN: mockOcPath,
    ASTERMON_LLM_BASE_URL: `http://127.0.0.1:${llmPort}/v1`,
    ASTERMON_LLM_API_KEY: "sk-mock-e2e-test-only",
    ASTERMON_LLM_MODEL: "deepseek-chat",
    ASTERMON_SETUP_TOKEN_REQUIRED: "false",
  };

  let hubProc = spawn(HUB_BIN, ["serve"], { env: hubEnv, stdio: ["ignore", "pipe", "pipe"] });
  let hubLog = "";
  hubProc.stdout.on("data", (d) => (hubLog += d.toString()));
  hubProc.stderr.on("data", (d) => (hubLog += d.toString()));
  let nodeProc = null;
  let browser = null;

  try {
    await waitForHealth(baseUrl);

    // 1. Setup admin account & login via API to enroll mock node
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

    // Enroll and run real astermon-node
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
    });

    // Wait for node online
    for (let i = 0; i < 30; i++) {
      const nr = await fetch(`${baseUrl}/api/ops/nodes`, { headers: { Cookie: loginCookie } });
      const nj = await nr.json();
      if (nj.items?.some((n) => n.online)) break;
      await new Promise((r) => setTimeout(r, 250));
    }

    // 2. Launch Playwright Chromium
    browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    const page = await context.newPage();
    page.on("pageerror", (err) => console.error("PAGEERROR:", err));
    page.on("console", (msg) => {
      if (msg.type() === "error") console.error("CONSOLE_ERROR:", msg.text());
    });
    let navigations = 0;
    page.on("framenavigated", (f) => {
      if (f === page.mainFrame()) navigations += 1;
    });

    console.log("[pw] goto", baseUrl);
    await page.goto(baseUrl, { waitUntil: "domcontentloaded" });
    await page.waitForSelector('input[name="username"], input[autocomplete="username"]', { timeout: 10000 });
    await page.fill('input[name="username"], input[autocomplete="username"]', "pwadmin");
    await page.fill('input[type="password"]', "Pw-Test-Password-123!");
    await page.click('button[type="submit"]');
    console.log("[pw] waiting for .taskbar");
    await page.waitForSelector(".taskbar", { timeout: 10000 });
    await page.waitForFunction(() => Boolean(window.astermon?.openApp), { timeout: 10000 });
    const navAfterLogin = navigations;

    const openApp = async (appId) => {
      await page.evaluate((id) => window.astermon.openApp(id), appId);
    };

    // Open Ops Agent
    await openApp("agent");
    await page.waitForSelector(".ops-agent-app", { timeout: 10000 });

    // Verify single-instance: opening Ops Agent again keeps 1 window & 1 taskbar entry
    await openApp("agent");
    const agentWindows = await page.locator(".ops-agent-app").count();
    assert.equal(agentWindows, 1, "Ops Agent must be single-instance");

    // Scope selector has web-01
    await page.waitForSelector('.ops-scope-bar select option', { state: "attached", timeout: 10000 });

    // Read prompt -> updates live WITHOUT reload
    await page.fill(".ops-composer-input", "Check overview of web-01");
    await page.press(".ops-composer-input", "Enter");
    await page.waitForSelector(".ops-bubble--assistant", { timeout: 15000 });
    assert.equal(navigations, navAfterLogin, "live update must happen without page reload");
    const usageText = await page.locator(".ops-usage-meter").textContent();
    assert.match(usageText || "", /4,623/, "usage meter must update after run");

    // XSS payload neutralization
    await page.fill(".ops-composer-input", "XSS_PAYLOAD");
    await page.press(".ops-composer-input", "Enter");
    await page.waitForFunction(
      () => document.querySelectorAll(".ops-bubble--assistant").length >= 2,
      null,
      { timeout: 15000 },
    );
    const xssFlag = await page.evaluate(() => window.__xss);
    assert.equal(xssFlag, undefined, "XSS script must not execute");
    assert.equal(await page.locator(".ops-md script").count(), 0);
    assert.equal(await page.locator(".ops-md img").count(), 0);

    // not_installed -> "not available"
    await page.fill(".ops-composer-input", "NOT_INSTALLED");
    await page.press(".ops-composer-input", "Enter");
    await page.waitForFunction(
      () => Array.from(document.querySelectorAll(".ops-tool-summary")).some((el) =>
        (el.textContent || "").includes("not available"),
      ),
      null,
      { timeout: 15000 },
    );

    // Mutate prompt -> inline approval card -> one-click Approve (no password) + Approvals window parity
    await page.fill(".ops-composer-input", "MUTATE_APPROVE");
    await page.press(".ops-composer-input", "Enter");
    await page.waitForSelector(".ops-inline-approval", { timeout: 15000 });

    // Open Approvals window & verify same pending item appears
    await openApp("approvals");
    await page.waitForSelector(".ops-approvals-app .ops-card", { timeout: 10000 });

    // Bring Ops Agent back to front and click Approve on inline card
    await openApp("agent");
    await page.locator(".ops-inline-approval button:has-text('Approve')").click();
    await page.waitForFunction(
      () => Array.from(document.querySelectorAll(".ops-bubble--assistant")).some((el) =>
        (el.textContent || "").includes("Restarted nginx.service"),
      ),
      null,
      { timeout: 15000 },
    );

    // Verify Ops Audit window shows audit rows
    await openApp("audit");
    await page.waitForSelector(".ops-audit-app table tbody tr", { timeout: 10000 });

    // Fleet Create Token flow: token, expiry, complete install command, copy button, URL hygiene, and single-use rejection
    await openApp("fleet");
    await page.waitForSelector(".ops-fleet-app input", { timeout: 10000 });
    await page.fill(".ops-fleet-app input", "pw-node-01");
    await page.click('.ops-fleet-app button:has-text("Create Enrollment Token")');
    await page.waitForSelector(".ops-fleet-app .ops-install-cmd", { timeout: 10000 });
    const tokenBoxText = await page.locator(".ops-fleet-app .ops-banner").innerText();
    assert.match(tokenBoxText, /expires in/i, "token expiry must be shown");
    const tokMatch = tokenBoxText.match(/enr_[0-9a-f]+/);
    assert.ok(tokMatch, "enrollment token must be displayed");
    const createdTok = tokMatch[0];
    const installCmdText = await page.locator(".ops-fleet-app .ops-install-cmd").innerText();
    assert.ok(installCmdText.includes(baseUrl), "install command must contain hub URL");
    assert.ok(installCmdText.includes(createdTok), "install command must contain created token");
    assert.equal(/<[A-Z_]+>/.test(installCmdText), false, "install command must have no placeholders");
    await page.click('.ops-fleet-app button:has-text("Copy Install Command")');
    const clipText = await page.evaluate(() => navigator.clipboard.readText());
    assert.equal(clipText, installCmdText, "Copy Install Command must copy full install text");
    assert.equal(page.url().includes(createdTok), false, "token must never appear in page URL");

    // Window scrolling at small window sizes (Fleet + Audit) while node is online
    await page.waitForSelector(".ops-fleet-app .ops-fleet-status .ops-card", { timeout: 10000 });
    await page.evaluate(() => {
      const fleetWin = document.querySelector(".ops-fleet-app")?.closest(".window");
      if (fleetWin instanceof HTMLElement) {
        fleetWin.style.left = "16px";
        fleetWin.style.top = "16px";
        fleetWin.style.width = "750px";
        fleetWin.style.height = "520px";
      }
    });
    const fleetInitial = await page.evaluate(() => {
      const el = document.querySelector(".ops-fleet-app");
      return el ? { scrollHeight: el.scrollHeight, clientHeight: el.clientHeight, scrollTop: el.scrollTop } : null;
    });
    assert.ok(fleetInitial, "Fleet window body must exist");
    assert.ok(
      fleetInitial.scrollHeight > fleetInitial.clientHeight,
      `Fleet content must overflow at 750x520 (scrollHeight=${fleetInitial.scrollHeight}, clientHeight=${fleetInitial.clientHeight})`,
    );
    const fleetBox = await page.locator(".ops-fleet-app").boundingBox();
    assert.ok(fleetBox, "Fleet bounding box must exist");
    await page.mouse.move(fleetBox.x + fleetBox.width / 2, fleetBox.y + fleetBox.height / 2);
    await page.mouse.wheel(0, 400);
    await page.waitForFunction(() => {
      const el = document.querySelector(".ops-fleet-app");
      return el && el.scrollTop > 0;
    }, null, { timeout: 5000 });

    await page.evaluate(() => {
      const el = document.querySelector(".ops-fleet-app");
      if (el instanceof HTMLElement) el.scrollTop = 0;
    });
    await page.click(".ops-fleet-app .ops-fleet-count-btn:first-child");
    await page.keyboard.press("PageDown");
    await page.keyboard.press("End");
    await page.waitForFunction(() => {
      const el = document.querySelector(".ops-fleet-app");
      if (!el || el.scrollTop <= 0) return false;
      const cards = el.querySelectorAll(".ops-cards .ops-card");
      const last = cards[cards.length - 1] || el.lastElementChild;
      if (!last) return false;
      const r = last.getBoundingClientRect();
      const wr = el.getBoundingClientRect();
      return r.bottom <= wr.bottom + 2 && r.top >= wr.top - 2;
    }, null, { timeout: 5000 });

    // Verify a second window (Audit) also avoids overflow:hidden on .win-body and scrolls at small size (750x220)
    await openApp("audit");
    await page.locator(".ops-audit-app table tbody tr").last().waitFor({ timeout: 10000 });
    await page.evaluate(() => {
      const apps = document.querySelectorAll(".ops-audit-app");
      const auditWin = apps[apps.length - 1]?.closest(".window");
      if (auditWin instanceof HTMLElement) {
        auditWin.style.left = "24px";
        auditWin.style.top = "24px";
        auditWin.style.width = "750px";
        auditWin.style.height = "220px";
      }
    });
    const auditInitial = await page.evaluate(() => {
      const apps = document.querySelectorAll(".ops-audit-app");
      const body = apps[apps.length - 1];
      const wrap = body?.querySelector(".ops-table-wrap");
      const cs = body ? getComputedStyle(body) : null;
      return body && wrap
        ? {
            overflowY: cs?.overflowY,
            scrollHeight: wrap.scrollHeight,
            clientHeight: wrap.clientHeight,
          }
        : null;
    });
    assert.ok(auditInitial, "Audit window body and table wrap must exist");
    assert.notEqual(auditInitial.overflowY, "hidden", "Audit .win-body must not clip with overflow: hidden");
    assert.ok(
      auditInitial.scrollHeight > auditInitial.clientHeight,
      `Audit table wrap must overflow at 750x220 (scrollHeight=${auditInitial.scrollHeight}, clientHeight=${auditInitial.clientHeight})`,
    );
    const auditWrap = page.locator(".ops-audit-app .ops-table-wrap").last();
    const auditBox = await auditWrap.boundingBox();
    assert.ok(auditBox, "Audit table wrap bounding box must exist");
    await page.mouse.move(auditBox.x + auditBox.width / 2, auditBox.y + auditBox.height / 2);
    await page.mouse.wheel(0, 200);
    await page.waitForFunction(() => {
      const apps = document.querySelectorAll(".ops-audit-app");
      const wrap = apps[apps.length - 1]?.querySelector(".ops-table-wrap");
      return wrap && wrap.scrollTop > 0;
    }, null, { timeout: 5000 });
    await page.evaluate(() => {
      const apps = document.querySelectorAll(".ops-audit-app");
      const wrap = apps[apps.length - 1]?.querySelector(".ops-table-wrap");
      if (wrap) wrap.scrollTop = 0;
    });
    await page.locator(".ops-audit-app table thead").last().click();
    await page.keyboard.press("PageDown");
    await page.waitForFunction(() => {
      const apps = document.querySelectorAll(".ops-audit-app");
      const wrap = apps[apps.length - 1]?.querySelector(".ops-table-wrap");
      return wrap && wrap.scrollTop > 0;
    }, null, { timeout: 5000 });

    // Part 0 Item 4a: Fleet status cards visible without scrolling at 800x560 and 1440x900
    const dismissBtn = page.locator('.ops-fleet-app button:has-text("Dismiss")');
    if (await dismissBtn.count()) await dismissBtn.click();
    for (const [w, h] of [[800, 560], [1440, 900]]) {
      await page.evaluate(([vw, vh]) => {
        const win = document.querySelector(".ops-fleet-app")?.closest(".window");
        if (win instanceof HTMLElement) {
          win.style.left = "0px";
          win.style.top = "0px";
          win.style.width = `${vw}px`;
          win.style.height = `${vh}px`;
          win.style.zIndex = "9999";
        }
        const app = document.querySelector(".ops-fleet-app");
        if (app) app.scrollTop = 0;
      }, [w, h]);
      const vis = await page.evaluate(() => {
        const app = document.querySelector(".ops-fleet-app");
        const row = document.querySelector(".ops-fleet-app table.ops-fleet-table tbody tr");
        if (!app || !row) return null;
        const ar = app.getBoundingClientRect();
        const rr = row.getBoundingClientRect();
        return { scrollTop: app.scrollTop, rowTop: rr.top, rowBottom: rr.bottom, appTop: ar.top, appBottom: ar.bottom };
      });
      assert.ok(vis && vis.scrollTop === 0, `Fleet must start at scrollTop=0 at ${w}x${h}`);
      assert.ok(vis.rowTop >= vis.appTop - 2 && vis.rowBottom <= vis.appBottom + 2, `Fleet primary node row must be visible without scrolling at ${w}x${h}: ${JSON.stringify(vis)}`);
    }

    // Seed extra nodes, long Ops Agent conversation, and many Approvals for Part 0 layout/scroll/focus tests
    const seedDbPath = path.join(dataDir, "astermon.db");
    const pySeed = [
      "import sqlite3, sys, time, hashlib",
      "db = sqlite3.connect(sys.argv[1], timeout=15.0)",
      "now = int(time.time() * 1000)",
      "cid = db.execute('SELECT id FROM ops_conversations LIMIT 1').fetchone()[0]",
      "nid = db.execute('SELECT id FROM nodes LIMIT 1').fetchone()[0]",
      "for i in range(10):",
      "    rid = f'run_pw_long_{i}'",
      "    db.execute(\"INSERT OR IGNORE INTO ops_runs (id, user_id, conversation_id, node_id, scope_node_ids, prompt, prompt_version, status, model, final_summary, created_at, finished_at) VALUES (?, 1, ?, ?, '[]', ?, 'v1', 'completed', 'deepseek-chat', ?, ?, ?)\", (rid, cid, nid, f'Long conversation turn {i}', f'Detailed diagnostic response line {i}\\n' * 4, now + i, now + i + 1))",
      "for i in range(12):",
      "    aid = f'apr_pw_many_{i}'",
      "    ah = hashlib.sha256(aid.encode()).hexdigest()",
      "    db.execute(\"INSERT OR IGNORE INTO approvals (id, run_id, node_id, tool, tool_version, args_json, action_hash, risk_level, requested_by, status, created_at, expires_at) VALUES (?, NULL, ?, 'service.restart', 1, '{\\\"unit\\\":\\\"nginx.service\\\"}', ?, 'high', 1, 'pending', ?, ?)\", (aid, nid, ah, now + i, now + 3600000))",
      "for i in range(8):",
      "    enid = f'node_pw_extra_{i}'",
      "    db.execute(\"INSERT OR IGNORE INTO nodes (id, label, status, agent_version, supported_tools, last_seen_at, created_at) VALUES (?, ?, 'enrolled', '0.10.1', '[]', ?, ?)\", (enid, f'extra-node-{i}', now - 120000, now - 300000))",
      "db.commit()",
    ].join("\n");
    execFileSync("python3", ["-", seedDbPath], { input: pySeed, stdio: ["pipe", "inherit", "inherit"] });

    // Part 0 Item 4b: Many-node reachability by wheel and keyboard at 800x560
    await page.locator('.ops-fleet-app .ops-toolbar button:has-text("Refresh")').click();
    await page.waitForFunction(() => document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr").length >= 9, null, { timeout: 10000 });
    // Many-node reachability by wheel and keyboard at 800x560
    await page.evaluate(() => {
      const win = document.querySelector(".ops-fleet-app")?.closest(".window");
      if (win instanceof HTMLElement) {
        win.style.width = "800px";
        win.style.height = "560px";
      }
      const app = document.querySelector(".ops-fleet-app");
      if (app) app.scrollTop = 0;
    });
    const fleet800Box = await page.locator(".ops-fleet-app").boundingBox();
    assert.ok(fleet800Box, "Fleet 800x560 bounding box must exist");
    await page.mouse.move(fleet800Box.x + fleet800Box.width / 2, fleet800Box.y + fleet800Box.height / 2);
    await page.mouse.wheel(0, 600);
    await page.waitForFunction(() => (document.querySelector(".ops-fleet-app")?.scrollTop || 0) > 0, null, { timeout: 5000 });
    await page.evaluate(() => {
      const app = document.querySelector(".ops-fleet-app");
      if (app) app.scrollTop = 0;
    });
    await page.click(".ops-fleet-app .ops-fleet-count-btn:first-child");
    await page.keyboard.press("End");
    await page.waitForFunction(() => {
      const app = document.querySelector(".ops-fleet-app");
      return Boolean(app && app.scrollTop > 0 && app.scrollTop + app.clientHeight >= app.scrollHeight - 4);
    }, null, { timeout: 5000 });

    // Part 0 Item 5: Focus indicator on interactive controls, input typing, global shortcut, text selection
    await page.evaluate(() => {
      const app = document.querySelector(".ops-fleet-app");
      if (app) app.scrollTop = 0;
    });
    await page.click(".ops-fleet-app .ops-fleet-count-btn:first-child");
    await page.keyboard.press("Tab");
    const focusInfo = await page.evaluate(() => {
      const active = document.activeElement;
      const app = document.querySelector(".ops-fleet-app");
      const cs = active ? getComputedStyle(active) : null;
      const appCs = app ? getComputedStyle(app) : null;
      return {
        tag: active?.tagName,
        outlineStyle: cs?.outlineStyle,
        outlineWidth: cs?.outlineWidth,
        userSelect: appCs?.userSelect,
      };
    });
    assert.notEqual(focusInfo.outlineStyle, "none", `Keyboard-tabbed control must show focus outline: ${JSON.stringify(focusInfo)}`);
    assert.equal(focusInfo.userSelect, "text", "Window body must allow text selection");
    await page.fill(".ops-fleet-app input", "focus-test-label");
    assert.equal(await page.inputValue(".ops-fleet-app input"), "focus-test-label", "Input inside window must accept typing");
    await page.click(".ops-fleet-app .ops-fleet-count-btn:first-child");
    await page.keyboard.press("?");
    await page.waitForSelector(".modal", { timeout: 5000 });
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !document.querySelector(".modal"), null, { timeout: 5000 });

    // Part 0 Item 3: Ops Agent (long conversation, composer pinned) and Approvals (many items scroll) at 800x560 and 1440x900
    await openApp("agent");
    await page.locator(".ops-agent-app .ops-conv-item").first().click();
    await page.waitForFunction(() => document.querySelectorAll(".ops-agent-app .ops-chat-turn").length >= 10, null, { timeout: 10000 });
    for (const [w, h] of [[800, 560], [1440, 900]]) {
      await page.evaluate(([vw, vh]) => {
        const win = document.querySelector(".ops-agent-app")?.closest(".window");
        if (win instanceof HTMLElement) {
          win.style.left = "0px";
          win.style.top = "0px";
          win.style.width = `${vw}px`;
          win.style.height = `${vh}px`;
          win.style.zIndex = "9999";
        }
      }, [w, h]);
      const agentMetrics = await page.evaluate(() => {
        const stream = document.querySelector(".ops-agent-app .ops-thread");
        const composer = document.querySelector(".ops-agent-app .ops-composer-input");
        const win = document.querySelector(".ops-agent-app")?.closest(".window");
        if (!stream || !composer || !win) return null;
        const sr = stream.getBoundingClientRect();
        const cr = composer.getBoundingClientRect();
        const wr = win.getBoundingClientRect();
        return {
          streamScrollH: stream.scrollHeight,
          streamClientH: stream.clientHeight,
          streamTop: sr.top,
          streamBottom: sr.bottom,
          composerTop: cr.top,
          composerBottom: cr.bottom,
          winTop: wr.top,
          winBottom: wr.bottom,
        };
      });
      assert.ok(agentMetrics && agentMetrics.streamScrollH > agentMetrics.streamClientH, `Ops Agent stream must overflow at ${w}x${h}: ${JSON.stringify(agentMetrics)}`);
      assert.ok(agentMetrics.composerBottom <= agentMetrics.winBottom + 2 && agentMetrics.composerTop >= agentMetrics.winTop, `Ops Agent composer must stay pinned and visible at ${w}x${h}: ${JSON.stringify(agentMetrics)}`);
      const streamBox = await page.locator(".ops-agent-app .ops-thread").boundingBox();
      assert.ok(streamBox, "Ops Agent stream bounding box must exist");
      const beforeScroll = await page.evaluate(() => document.querySelector(".ops-agent-app .ops-thread")?.scrollTop || 0);
      await page.mouse.move(streamBox.x + streamBox.width / 2, streamBox.y + streamBox.height / 2);
      await page.mouse.wheel(0, -300);
      await page.waitForFunction((prev) => (document.querySelector(".ops-agent-app .ops-thread")?.scrollTop ?? prev) !== prev, beforeScroll, { timeout: 5000 });
    }

    await openApp("approvals");
    await page.waitForFunction(() => {
      const apps = document.querySelectorAll(".ops-approvals-app");
      const last = apps[apps.length - 1];
      return last && last.querySelectorAll(".ops-cards .ops-card").length >= 10;
    }, null, { timeout: 10000 });
    for (const [w, h] of [[800, 560], [1440, 900]]) {
      await page.evaluate(([vw, vh]) => {
        const apps = document.querySelectorAll(".ops-approvals-app");
        const last = apps[apps.length - 1];
        const win = last?.closest(".window");
        if (win instanceof HTMLElement) {
          win.style.left = "0px";
          win.style.top = "0px";
          win.style.width = `${vw}px`;
          win.style.height = `${vh}px`;
          win.style.zIndex = "9999";
        }
        const cards = last?.querySelector(".ops-cards");
        if (cards) cards.scrollTop = 0;
      }, [w, h]);
      const aprMetrics = await page.evaluate(() => {
        const apps = document.querySelectorAll(".ops-approvals-app");
        const cards = apps[apps.length - 1]?.querySelector(".ops-cards");
        return cards ? { scrollHeight: cards.scrollHeight, clientHeight: cards.clientHeight, scrollTop: cards.scrollTop } : null;
      });
      assert.ok(aprMetrics && aprMetrics.scrollHeight > aprMetrics.clientHeight, `Approvals list must overflow at ${w}x${h}: ${JSON.stringify(aprMetrics)}`);
      const aprBox = await page.locator(".ops-approvals-app .ops-cards").last().boundingBox();
      assert.ok(aprBox, "Approvals cards bounding box must exist");
      await page.mouse.move(aprBox.x + aprBox.width / 2, aprBox.y + aprBox.height / 2);
      await page.mouse.wheel(0, 300);
      await page.waitForFunction(() => {
        const apps = document.querySelectorAll(".ops-approvals-app");
        const cards = apps[apps.length - 1]?.querySelector(".ops-cards");
        return (cards?.scrollTop || 0) > 0;
      }, null, { timeout: 5000 });
    }

    // Part E Item 3: Fleet-first Overview, global scope, Resource Monitor, Fleet redesign, Control Panel > Updates
    const scopeSel = page.locator("select.taskbar-scope-select");
    await scopeSel.waitFor({ timeout: 5000 });
    assert.equal(await scopeSel.inputValue(), "fleet", "Default global scope must be fleet");
    const overviewCard = page.locator('[data-testid="fleet-overview"]');
    await overviewCard.waitFor({ timeout: 5000 });
    const overviewText = await overviewCard.innerText();
    assert.match(overviewText, /\d+\s+online/i, "Fleet Overview must show online node count");
    assert.equal(
      await overviewCard.locator('button:text-is("Approve"), button:text-is("Reject"), button:text-is("Request Update"), button:text-is("Revoke")').count(),
      0,
      "Fleet Overview landing card must be read-only without mutating action buttons",
    );

    // Seed an old-agent node (0.9.0, no metrics) for uniform absent-metric checks
    const oldNodeSeed = [
      "import sqlite3, sys, time",
      "db = sqlite3.connect(sys.argv[1], timeout=15.0)",
      "now = int(time.time() * 1000)",
      "db.execute(\"INSERT OR IGNORE INTO nodes (id, label, status, agent_version, supported_tools, last_seen_at, created_at) VALUES ('node_pw_old', 'legacy-node-090', 'enrolled', '0.9.0', '[\\\"overview\\\"]', ?, ?)\", (now - 180000, now - 600000))",
      "db.commit()",
    ].join("\n");
    execFileSync("python3", ["-", seedDbPath], { input: oldNodeSeed, stdio: ["pipe", "inherit", "inherit"] });

    // Resource Monitor: fleet view -> node view -> close stops polling
    await openApp("monitor");
    await page.waitForSelector(".monitor-app table", { timeout: 10000 });
    const onlineOpt = await scopeSel.evaluate((el) => {
      const opts = Array.from(el.options).map((o) => o.value);
      return opts.find((v) => v.startsWith("node:") && !v.includes("extra") && !v.includes("old")) || "";
    });
    assert.ok(onlineOpt, "Taskbar scope selector must include the online node");
    await scopeSel.selectOption(onlineOpt);
    await page.waitForFunction(() => (document.querySelector(".monitor-app")?.textContent || "").includes("CPU"), null, { timeout: 5000 });
    await page.waitForFunction(
      () => /Fleet Overview \(/.test(document.querySelector('[data-testid="fleet-overview"]')?.textContent || ""),
      null,
      { timeout: 5000 },
    );

    // Approvals reflects global node scope
    await openApp("approvals");
    await page.waitForSelector(".ops-approvals-app", { timeout: 5000 });
    const aprScopedText = await page.locator(".ops-approvals-app").last().innerText();
    assert.ok(aprScopedText.length > 0, "Approvals must render in node scope");
    await page.locator('section.window[data-app-id="approvals"] button.win-control[aria-label="Close"]').last().click({ force: true });

    // Control Panel > Profile remains hub-scoped regardless of global node scope
    await openApp("controlpanel");
    await page.waitForSelector(".app-controlpanel", { timeout: 5000 });
    const cpText = await page.locator(".app-controlpanel").innerText();
    assert.ok(cpText.includes("Profile") || cpText.includes("Account"), "Control Panel Profile must stay hub-scoped");
    await page.locator('section.window[data-app-id="controlpanel"] button.win-control[aria-label="Close"]').click({ force: true });

    await scopeSel.selectOption("fleet");
    await page.waitForFunction(
      () => (document.querySelector('[data-testid="fleet-overview"] .fleet-overview-title')?.textContent || "").trim() === "Fleet Overview",
      null,
      { timeout: 5000 },
    );

    // Close Monitor and all open windows cleanly, then assert periodic /api/ops/fleet/summaries polling stops
    await page.evaluate(() => {
      document.querySelectorAll('section.window button.win-control[aria-label="Close"]').forEach((b) => {
        if (b instanceof HTMLElement) b.click();
      });
    });
    let summaryRequests = 0;
    const onReq = (req) => {
      if (req.url().includes("/api/ops/fleet/summaries") || req.url().includes("/api/monitor")) {
        summaryRequests += 1;
      }
    };
    page.on("request", onReq);
    await page.waitForTimeout(2500);
    page.off("request", onReq);
    assert.equal(summaryRequests, 0, `Polling must stop after Resource Monitor closes (saw ${summaryRequests} requests)`);

    // Fleet redesign: header counts, filters, sorting, no update button, 5 detail tabs, old-agent state, add-node, rename, revoke
    await openApp("fleet");
    await page.waitForSelector(".ops-fleet-app table.ops-fleet-table tbody tr", { timeout: 10000 });
    assert.equal(
      await page.locator('.ops-fleet-app button:has-text("Request Update")').count(),
      0,
      "Fleet must not contain update buttons",
    );

    // Offline dimmed state + Offline header filter
    assert.ok(
      (await page.locator(".ops-fleet-app table.ops-fleet-table tbody tr.is-dimmed").count()) >= 8,
      "Offline/stale nodes must have dimmed row state",
    );
    await page.click('.ops-fleet-app .ops-fleet-count-btn:has-text("Offline")');
    await page.waitForFunction(
      () => document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr.is-dimmed").length >= 8,
      null,
      { timeout: 5000 },
    );
    await page.click('.ops-fleet-app .ops-fleet-count-btn:has-text("All")');
    await page.waitForFunction(
      () => document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr").length >= 10,
      null,
      { timeout: 5000 },
    );

    // Sorting by Label
    const firstBeforeSort = await page.locator(".ops-fleet-app table.ops-fleet-table tbody tr").first().innerText();
    await page.click('.ops-fleet-app table.ops-fleet-table thead th button:has-text("Label")');
    const firstAfterSort = await page.locator(".ops-fleet-app table.ops-fleet-table tbody tr").first().innerText();
    assert.notEqual(firstBeforeSort, firstAfterSort, "Clicking Label header must sort Fleet table");

    // Old-agent detail tabs ("Overview", "Resources", "Services", "Activity", "Policy")
    await page.locator('.ops-fleet-app table.ops-fleet-table tbody tr:has-text("legacy-node-090")').click();
    for (const tabLabel of ["Overview", "Resources", "Services", "Activity", "Policy"]) {
      await page.click(`.ops-fleet-app .ops-fleet-status button:has-text("${tabLabel}")`);
    }
    await page.click('.ops-fleet-app .ops-fleet-status button:has-text("Overview")');
    assert.ok(
      (await page.locator(".ops-fleet-app .ops-fleet-status").innerText()).includes("not reported by this agent version"),
      "Old-agent Fleet detail must render uniform absent-metric state",
    );

    // Also verify old-agent "not reported by this agent version" in Resource Monitor
    await openApp("monitor");
    await page.waitForSelector('.monitor-app select.mon-scope-select option[value="node:node_pw_old"]', { state: "attached", timeout: 5000 });
    await page.locator(".monitor-app select.mon-scope-select").selectOption("node:node_pw_old");
    await page.waitForFunction(
      () => (document.querySelector(".monitor-app")?.textContent || "").includes("not reported by this agent version"),
      null,
      { timeout: 5000 },
    );
    await page.locator(".monitor-app select.mon-scope-select").selectOption("fleet");
    await page.locator('section.window[data-app-id="monitor"] button.win-control[aria-label="Close"]').last().click({ force: true });

    // Add-node --enable-self-update + token shown once + pending tokens list/revoke
    await page.fill(".ops-fleet-app .ops-toolbar input[type='text']", "pw-selfup-01");
    await page.locator('.ops-fleet-app .ops-toolbar label:has-text("Enable self-update") input[type="checkbox"]').check();
    await page.click('.ops-fleet-app button:has-text("Create Enrollment Token")');
    await page.waitForSelector(".ops-fleet-app .ops-install-cmd", { timeout: 10000 });
    const selfUpBanner = await page.locator(".ops-fleet-app .ops-banner--ok").first().innerText();
    const selfUpTokMatch = selfUpBanner.match(/enr_[0-9a-f]+/);
    assert.ok(selfUpTokMatch, "self-update token must be shown before Dismiss");
    const selfUpTok = selfUpTokMatch[0];
    const selfUpCmd = await page.locator(".ops-fleet-app .ops-install-cmd").innerText();
    assert.ok(selfUpCmd.includes("--enable-self-update"), "Install command must include --enable-self-update when checked");
    await page.click('.ops-fleet-app button:has-text("Dismiss")');
    assert.equal(
      /enr_[0-9a-f]+/.test(await page.locator(".ops-fleet-app").innerText()),
      false,
      "Enrollment token must be cleared from DOM after Dismiss",
    );
    assert.equal(hubLog.includes(createdTok), false, "Enrollment token must never appear in server logs");
    assert.equal(hubLog.includes(selfUpTok), false, "Self-update enrollment token must never appear in server logs");
    await page.waitForFunction(
      () => /Pending Unused Enrollment Tokens/i.test(document.querySelector(".ops-fleet-app")?.textContent || ""),
      null,
      { timeout: 5000 },
    );
    const pendingRow = page.locator('.ops-fleet-app .ops-fleet-pending-tokens .ops-item-top:has-text("pw-selfup-01")');
    await pendingRow.locator('button:has-text("Revoke")').click();
    await page.waitForFunction(
      () => !(document.querySelector(".ops-fleet-app")?.innerText || "").includes("pw-selfup-01"),
      null,
      { timeout: 5000 },
    );

    // Rename & Revoke confirmation on seeded node
    const extra0Row = page.locator('.ops-fleet-app table.ops-fleet-table tbody tr:has-text("extra-node-0")');
    await extra0Row.locator('button:has-text("Rename")').click();
    await page.fill('.ops-fleet-app input[value="extra-node-0"], .ops-fleet-app .ops-banner input[type="text"]', "extra-node-0-renamed");
    await page.click('.ops-fleet-app .ops-banner button:has-text("Save")');
    await page.waitForFunction(
      () => (document.querySelector(".ops-fleet-app table.ops-fleet-table")?.innerText || "").includes("extra-node-0-renamed"),
      null,
      { timeout: 5000 },
    );
    const extra1Row = page.locator('.ops-fleet-app table.ops-fleet-table tbody tr:has-text("extra-node-1")');
    await extra1Row.locator('button:has-text("Revoke")').click();
    const revokeConfirmText = await page.locator(".ops-fleet-app .ops-fleet-dialogs .ops-banner").innerText();
    assert.ok(revokeConfirmText.includes("extra-node-1"), `Revoke confirmation must name the node, got: ${revokeConfirmText}`);
    await page.click('.ops-fleet-app .ops-banner button:has-text("Confirm Revoke")');
    await page.waitForFunction(
      () => !(document.querySelector(".ops-fleet-app table.ops-fleet-table")?.innerText || "").includes("extra-node-1"),
      null,
      { timeout: 5000 },
    );

    // Control Panel > Updates: read-only Hub row, disabled reasons, compatibility gating, single update & canary rollout
    let latestVersionMock = "0.10.2";
    let rolloutCalls = 0;
    let singleUpdateCalls = 0;
    const mockEligibleSummaries = [
      {
        nodeId: "node_canary",
        label: "canary-01",
        status: "online",
        online: true,
        isLocal: false,
        enrolledAt: Date.now() - 3600000,
        lastSeenAt: Date.now(),
        agentVersion: "0.10.0",
        latestVersion: "0.10.2",
        updateAvailable: true,
        osShort: "AlmaLinux 10",
        kernelShort: "6.12",
        arch: "x86_64",
        cores: 2,
        uptimeSecs: 1000,
        cpuPercent: 10,
        load1: 0.1,
        load5: 0.1,
        load15: 0.1,
        memUsedBytes: 1024,
        memTotalBytes: 4096,
        memUsedPercent: 25,
        swapUsedBytes: 0,
        swapTotalBytes: 0,
        mounts: [],
        maxDiskPercent: 20,
        failedServiceCount: 0,
        allowSelfUpdate: true,
        mutateEnabled: true,
        allowedToolsCount: 5,
        lastUpdateAt: null,
        lastUpdateStatus: null,
        hubFingerprint: null,
        history: [],
      },
      {
        nodeId: "node_rest",
        label: "web-02",
        status: "online",
        online: true,
        isLocal: false,
        enrolledAt: Date.now() - 3600000,
        lastSeenAt: Date.now(),
        agentVersion: "0.10.0",
        latestVersion: "0.10.2",
        updateAvailable: true,
        osShort: "AlmaLinux 10",
        kernelShort: "6.12",
        arch: "x86_64",
        cores: 2,
        uptimeSecs: 1000,
        cpuPercent: 15,
        load1: 0.2,
        load5: 0.2,
        load15: 0.2,
        memUsedBytes: 1024,
        memTotalBytes: 4096,
        memUsedPercent: 25,
        swapUsedBytes: 0,
        swapTotalBytes: 0,
        mounts: [],
        maxDiskPercent: 20,
        failedServiceCount: 0,
        allowSelfUpdate: true,
        mutateEnabled: true,
        allowedToolsCount: 5,
        lastUpdateAt: null,
        lastUpdateStatus: null,
        hubFingerprint: null,
        history: [],
      },
      {
        nodeId: "node_blocked",
        label: "blocked-03",
        status: "online",
        online: true,
        isLocal: false,
        enrolledAt: Date.now() - 3600000,
        lastSeenAt: Date.now(),
        agentVersion: "0.10.0",
        latestVersion: "0.10.2",
        updateAvailable: true,
        osShort: "AlmaLinux 10",
        kernelShort: "6.12",
        arch: "x86_64",
        cores: 2,
        uptimeSecs: 1000,
        cpuPercent: 5,
        load1: 0.1,
        load5: 0.1,
        load15: 0.1,
        memUsedBytes: 1024,
        memTotalBytes: 4096,
        memUsedPercent: 25,
        swapUsedBytes: 0,
        swapTotalBytes: 0,
        mounts: [],
        maxDiskPercent: 20,
        failedServiceCount: 0,
        allowSelfUpdate: false,
        mutateEnabled: false,
        allowedToolsCount: 5,
        lastUpdateAt: null,
        lastUpdateStatus: null,
        hubFingerprint: null,
        history: [],
      },
    ];
    await page.route("**/api/ops/fleet/summaries*", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          items: mockEligibleSummaries,
          hubVersion: "0.10.1",
          channel: "stable",
          latestVersion: latestVersionMock,
        }),
      });
    });
    await page.route("**/api/system/updates*", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          currentVersion: "0.10.1",
          latestVersion: latestVersionMock,
          updateAvailable: false,
          channel: "stable",
          checkedAt: Date.now(),
        }),
      });
    });
    await page.route("**/api/ops/nodes/updates/latest*", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          channel: "stable",
          release: {
            channel: "stable",
            latestVersion: latestVersionMock,
            tagName: `v${latestVersionMock}`,
            releaseUrl: `https://github.com/willtanoe/astermon/releases/tag/v${latestVersionMock}`,
            fetchedAtMs: Date.now(),
            assets: {
              x86_64: { filename: `astermon-node-${latestVersionMock}-linux-x86_64.tar.gz`, sha256: "deadbeef", sizeBytes: 1234 },
            },
          },
          error: null,
        }),
      });
    });
    await page.route("**/api/ops/nodes/*/self-update", async (route) => {
      singleUpdateCalls += 1;
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ approvalId: "apr_mock_up_1", actionHash: "hash_1", version: latestVersionMock }),
      });
    });
    await page.route("**/api/ops/nodes/updates/rollout", async (route) => {
      if (route.request().method() === "POST") {
        rolloutCalls += 1;
        await route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            rollout: {
              id: "roll_pw_1",
              targetVersion: latestVersionMock,
              status: "stopped",
              stopReason: "canary health check failed",
              createdAt: Date.now(),
              items: [
                { nodeId: "node_canary", label: "canary-01", isCanary: true, stage: "failed", reason: "canary health check failed" },
                { nodeId: "node_rest", label: "web-02", isCanary: false, stage: "skipped", reason: "stopped after canary failure" },
              ],
            },
          }),
        });
        return;
      }
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ rollout: null }) });
    });

    // Fleet "update available" badge opens Control Panel > Updates
    await page.locator('.ops-fleet-app .ops-toolbar button:has-text("Refresh")').click();
    await page.waitForSelector(".ops-fleet-app .ops-update-link-badge", { timeout: 5000 });
    await page.locator(".ops-fleet-app .ops-update-link-badge").first().click();
    await page.waitForFunction(
      () => (document.querySelector(".app-controlpanel")?.innerText || "").includes("Astermon Hub (Read-only)"),
      null,
      { timeout: 10000 },
    );
    const updatesText = await page.locator(".app-controlpanel").innerText();
    assert.ok(updatesText.includes("Astermon Hub (Read-only)"), "Hub row must be read-only");
    assert.ok(updatesText.includes("Unavailable"), "Nodes with self-update disabled must show Unavailable");
    assert.ok(
      updatesText.includes("Self-update disabled"),
      `Disabled reason must explain self-update disabled, got: ${updatesText}`,
    );
    assert.ok(updatesText.includes("Update All Eligible (2)"), "Two eligible nodes must be offered for rollout");

    // Single node update request
    await page.locator('.app-controlpanel button:has-text("Request Update")').first().click();
    await page.waitForFunction(() => true);
    assert.equal(singleUpdateCalls, 1, "Single Request Update must call self-update endpoint");

    // Sequential canary rollout stopping on failure
    await page.locator('.app-controlpanel button:has-text("Update All Eligible (2)")').click();
    await page.waitForFunction(
      () => (document.querySelector(".app-controlpanel")?.innerText || "").includes("canary health check failed"),
      null,
      { timeout: 5000 },
    );
    assert.equal(rolloutCalls, 1, "Update All Eligible must call rollout endpoint");

    // Compatibility gating: minor > hub disables all node updates with explicit reason
    latestVersionMock = "0.11.0";
    await page.locator('.app-controlpanel button:has-text("Check now")').first().click();
    await page.waitForFunction(
      () => {
        const t = document.querySelector(".app-controlpanel")?.innerText || "";
        return t.includes("Update All Eligible (0)") && t.includes("does not support node 0.11.0");
      },
      null,
      { timeout: 5000 },
    );

    await page.unroute("**/api/ops/fleet/summaries*");
    await page.unroute("**/api/system/updates*");
    await page.unroute("**/api/ops/nodes/updates/latest*");
    await page.unroute("**/api/ops/nodes/*/self-update");
    await page.unroute("**/api/ops/nodes/updates/rollout");

    // Consuming token once with astermon-node enroll works, reusing it fails with a clear rejection message
    const pwTokFile = path.join(tmp, "pw-enr.tok");
    fs.writeFileSync(pwTokFile, createdTok, { mode: 0o600 });
    const pwState1 = path.join(tmp, "pw-state-1");
    const pwState2 = path.join(tmp, "pw-state-2");
    fs.mkdirSync(pwState1, { recursive: true });
    fs.mkdirSync(pwState2, { recursive: true });
    const runEnroll = (stateDir) =>
      new Promise((resolve) => {
        const p = spawn(NODE_BIN, [
          "enroll",
          "--hub-url",
          baseUrl,
          "--token-file",
          pwTokFile,
          "--state-dir",
          stateDir,
        ]);
        let stderr = "";
        p.stderr.on("data", (d) => (stderr += d.toString()));
        p.on("exit", (code) => resolve({ code, stderr }));
      });
    const res1 = await runEnroll(pwState1);
    assert.equal(res1.code, 0, `first enroll must succeed, got stderr: ${res1.stderr}`);
    const res2 = await runEnroll(pwState2);
    assert.notEqual(res2.code, 0, "reused token must be rejected");
    assert.match(res2.stderr, /invalid|used|expired|unauthorized/i, "rejected token must print clear message");

    // Live add-node success state: connect enrolled pw-node-01 and verify Fleet shows it online
    const pwNode1Proc = spawn(NODE_BIN, ["run", "--state-dir", pwState1], { stdio: ["ignore", "pipe", "pipe"] });
    try {
      await openApp("fleet");
      await page.waitForFunction(
        () => {
          const rows = Array.from(document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr"));
          return rows.some((r) => (r.textContent || "").includes("pw-node-01") && !r.classList.contains("is-dimmed"));
        },
        null,
        { timeout: 10000 },
      );
    } finally {
      pwNode1Proc.kill("SIGTERM");
    }

    // Queued/running run recovery after hub restart
    const dbPath = path.join(dataDir, "astermon.db");
    const pyRec = [
      "import sqlite3, sys, time",
      "db = sqlite3.connect(sys.argv[1], timeout=15.0)",
      "now = int(time.time() * 1000)",
      "cid = db.execute('SELECT id FROM ops_conversations LIMIT 1').fetchone()[0]",
      "nid = db.execute('SELECT id FROM nodes LIMIT 1').fetchone()[0]",
      "db.execute(\"INSERT INTO ops_runs (id, user_id, conversation_id, node_id, scope_node_ids, prompt, prompt_version, status, model, created_at) VALUES ('run_pw_rec', 1, ?, ?, '[]', 'Restart recovery check', 'v1', 'running', 'deepseek-chat', ?)\", (cid, nid, now))",
      "db.commit()",
    ].join("\n");
    execFileSync("python3", ["-", dbPath], { input: pyRec, stdio: ["pipe", "inherit", "inherit"] });
    hubProc.kill("SIGTERM");
    await new Promise((r) => hubProc.once("exit", r));
    hubProc = spawn(HUB_BIN, ["serve"], { env: hubEnv, stdio: ["ignore", "pipe", "pipe"] });
    await waitForHealth(baseUrl);
    await page.reload({ waitUntil: "domcontentloaded" });
    await page.waitForSelector(".taskbar", { timeout: 10000 });
    await page.waitForFunction(() => Boolean(window.astermon?.openApp), { timeout: 10000 });
    // Explicitly wait for the running node to reconnect and be online again after hub restart
    await page.waitForFunction(
      async () => {
        const res = await fetch("/api/ops/fleet/summaries");
        if (!res.ok) return false;
        const data = await res.json();
        return Array.isArray(data.items) && data.items.some((n) => n.online === true);
      },
      null,
      { timeout: 15000 },
    );
    await openApp("agent");
    await page.waitForFunction(
      () => (document.body.innerText || "").includes("hub_restarted"),
      null,
      { timeout: 15000 },
    );

    console.log("PLAYWRIGHT E2E ALL ASSERTIONS PASSED");
  } catch (err) {
    console.error("[pw] HUB LOGS TAIL:\n" + hubLog.slice(-2000));
    throw err;
  } finally {
    if (browser) await browser.close().catch(() => {});
    if (nodeProc) nodeProc.kill("SIGTERM");
    if (hubProc) hubProc.kill("SIGTERM");
    llmServer.close();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  console.log(`::error::${String(err?.stack || err).replace(/\n/g, " | ").slice(0, 600)}`);
  process.exit(1);
});
