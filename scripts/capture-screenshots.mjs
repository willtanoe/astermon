#!/usr/bin/env node
// Captures clean 1440x900 demo screenshots into docs/images/ using Playwright Chromium.
// Uses only synthetic demo data (demo account, web-01 / db-01 / edge-01 / web-02) and fails if
// any screenshot is missing, empty, or contains secret patterns or private IPs.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(path.join(process.cwd(), "package.json"));
const { chromium } = require("playwright");

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const OUT_DIR = path.resolve(process.env.ASTERMON_SCREENSHOT_DIR || path.join(ROOT, "docs/images"));
const HUB_BIN =
  process.env.ASTERMON_BIN ||
  (fs.existsSync(path.join(ROOT, "target/release/astermon-hub"))
    ? path.join(ROOT, "target/release/astermon-hub")
    : path.join(ROOT, "target/debug/astermon-hub"));

const EXPECTED_FILES = [
  "desktop.png",
  "fleet-status.png",
  "agent-chat.png",
  "approvals.png",
  "ops-audit.png",
  "security-panel.png",
  "resource-monitor.png",
];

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
  throw new Error(`Demo hub did not become healthy at ${baseUrl}`);
}

function assertCleanPageText(text, label) {
  const forbidden = [
    /sk-[A-Za-z0-9]{16,}/,
    /enr_[0-9a-f]{16,}/,
    /astermon_setup_[0-9a-f]{16,}/,
    /Bearer\s+[A-Za-z0-9._-]{16,}/,
    /\b10\.\d{1,3}\.\d{1,3}\.\d{1,3}\b/,
    /\b192\.168\.\d{1,3}\.\d{1,3}\b/,
    /\b172\.(?:1[6-9]|2\d|3[01])\.\d{1,3}\.\d{1,3}\b/,
  ];
  for (const re of forbidden) {
    assert.equal(re.test(text), false, `Forbidden pattern ${re} leaked in ${label}`);
  }
}

async function main() {
  assert.ok(fs.existsSync(HUB_BIN), `missing hub binary: ${HUB_BIN}`);
  fs.mkdirSync(OUT_DIR, { recursive: true });

  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "astermon-shots-"));
  const dataDir = path.join(tmp, "hub-data");
  fs.mkdirSync(dataDir, { recursive: true });

  const hubPort = await freePort();
  const baseUrl = `http://127.0.0.1:${hubPort}`;
  const hubProc = spawn(HUB_BIN, ["serve"], {
    env: {
      ...process.env,
      ASTERMON_BIND: `127.0.0.1:${hubPort}`,
      ASTERMON_DATA_DIR: dataDir,
      ASTERMON_SETUP_TOKEN_REQUIRED: "false",
    },
    stdio: ["ignore", "pipe", "pipe"],
  });

  let hubLog = "";
  hubProc.stdout.on("data", (d) => (hubLog += d.toString()));
  hubProc.stderr.on("data", (d) => (hubLog += d.toString()));

  let browser = null;
  try {
    await waitForHealth(baseUrl);
    const setupRes = await fetch(`${baseUrl}/api/setup`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: baseUrl },
      body: JSON.stringify({ username: "demo", password: "Demo-Password-123!" }),
    });
    assert.equal(setupRes.status, 201, `setup failed: ${setupRes.status}`);

    // Seed clean demo nodes/runs/approvals in SQLite.
    const { execFileSync } = await import("node:child_process");
    const dbPath = path.join(dataDir, "astermon-hub.db");
    const pySeed = [
      "import json, sqlite3, sys, time",
      "db = sqlite3.connect(sys.argv[1], timeout=15.0)",
      "now = int(time.time() * 1000)",
      "for nid, lbl in [('node_demo_web01', 'web-01'), ('node_demo_db01', 'db-01'), ('node_demo_edge01', 'edge-01')]:",
      "    db.execute(\"INSERT OR IGNORE INTO nodes (id, label, status, agent_version, supported_tools, last_seen_at, created_at) VALUES (?, ?, 'enrolled', '0.10.0', ?, ?, ?)\", (nid, lbl, json.dumps(['node_overview', 'service_status', 'service_reload']), now, now))",
      "db.execute(\"INSERT OR IGNORE INTO ops_conversations (id, user_id, title, scope_mode, scope_node_ids, created_at, updated_at) VALUES ('conv_demo', 1, 'Inspect web-01 nginx health', 'single', ?, ?, ?)\", (json.dumps(['node_demo_web01']), now, now))",
      "db.execute(\"INSERT OR IGNORE INTO ops_runs (id, user_id, conversation_id, node_id, scope_node_ids, prompt, prompt_version, status, model, input_tokens, output_tokens, cost_usd, active_ms, final_summary, created_at, started_at, finished_at) VALUES ('run_demo_1', 1, 'conv_demo', 'node_demo_web01', ?, 'Check nginx status on web-01 and reload if needed', 'v1', 'waiting_approval', 'deepseek-v4.1-flash', 4200, 310, 0.0007, 1400, NULL, ?, ?, NULL)\", (json.dumps(['node_demo_web01']), now, now))",
      "db.execute(\"INSERT OR IGNORE INTO ops_steps (run_id, seq, step_type, tool, args_json, output_json, approval_id, status, created_at) VALUES ('run_demo_1', 1, 'tool_read', 'service_status', ?, ?, NULL, 'completed', ?)\", (json.dumps({'unit': 'nginx.service'}), json.dumps({'active': True, 'sub': 'running'}), now))",
      "db.execute(\"INSERT OR IGNORE INTO ops_steps (run_id, seq, step_type, tool, args_json, output_json, approval_id, status, created_at) VALUES ('run_demo_1', 2, 'approval_wait', 'service_reload', ?, NULL, 'apr_demo_1', 'waiting_approval', ?)\", (json.dumps({'unit': 'nginx.service'}), now))",
      "db.execute(\"INSERT OR IGNORE INTO approvals (id, run_id, node_id, tool, tool_version, args_json, action_hash, risk_level, requested_by, status, created_at, expires_at) VALUES ('apr_demo_1', 'run_demo_1', 'node_demo_web01', 'service_reload', 1, ?, '4f9a8c12b3e4d5f6a7b8c9d0e1f2a3b4', 'low', 1, 'pending', ?, ?)\", (json.dumps({'unit': 'nginx.service'}), now, now + 600000))",
      "db.commit()",
    ].join("\n");
    execFileSync("python3", ["-", dbPath], { input: pySeed, stdio: ["pipe", "inherit", "inherit"] });

    browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    page.on("pageerror", (err) => console.error("PAGEERROR:", err));
    page.on("console", (msg) => {
      if (msg.type() === "error") console.error("CONSOLE_ERROR:", msg.text());
    });

    console.log("[shots] goto", baseUrl);
    await page.goto(baseUrl, { waitUntil: "domcontentloaded" });
    await page.waitForSelector('input[name="username"], input[autocomplete="username"]', { timeout: 10000 });
    await page.fill('input[name="username"], input[autocomplete="username"]', "demo");
    await page.fill('input[type="password"]', "Demo-Password-123!");
    await page.click('button[type="submit"]');
    console.log("[shots] waiting for .ops-shell");
    await page.waitForSelector(".ops-shell", { timeout: 10000 });
    await page.waitForFunction(() => Boolean(window.astermon?.openApp), { timeout: 10000 });
    await page.waitForTimeout(400);

    const openApp = async (appId) => {
      await page.evaluate((id) => window.astermon.openApp(id), appId);
    };

    const shot = async (filename) => {
      const text = await page.locator("body").innerText();
      assertCleanPageText(text, filename);
      const outPath = path.join(OUT_DIR, filename);
      await page.screenshot({ path: outPath });
      const stat = fs.statSync(outPath);
      assert.ok(stat.size > 5000, `Screenshot ${filename} is unexpectedly small (${stat.size} bytes)`);
    };

    await shot("desktop.png");

    await openApp("agent");
    await page.waitForSelector(".ops-agent-app .ops-inline-approval", { timeout: 10000 });
    await page.waitForTimeout(300);
    await shot("agent-chat.png");

    await openApp("approvals");
    await page.waitForSelector(".ops-approvals-app .ops-card", { timeout: 10000 });
    await page.waitForTimeout(300);
    await shot("approvals.png");

    await openApp("fleet");
    await page.waitForSelector(".ops-fleet-app", { timeout: 10000 });
    await page.click('.ops-fleet-app button:has-text("+ Add Node")');
    await page.waitForSelector(".ui-drawer input", { timeout: 10000 });
    await page.fill(".ui-drawer input", "web-02");
    await page.click('.ui-drawer button:has-text("Create Enrollment Token")');
    await page.waitForSelector(".ui-drawer .ops-install-cmd", { timeout: 10000 });
    await page.evaluate(() => {
      const el = document.querySelector(".ui-drawer .ops-banner");
      if (!el) return;
      const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      let node;
      while ((node = walker.nextNode())) {
        if (/enr_[0-9a-f]+/.test(node.nodeValue || "")) {
          node.nodeValue = node.nodeValue.replace(/enr_[0-9a-f]+/g, "<ENROLL_TOKEN>");
        }
      }
    });
    await page.waitForTimeout(200);
    await shot("fleet-status.png");

    await openApp("audit");
    await page.waitForSelector(".ops-audit-app", { timeout: 10000 });
    await page.click('.ops-audit-app button:has-text("Verify Chain")');
    await page.locator(".ops-audit-app").getByText("Hash-chain verified").waitFor({ timeout: 10000 });
    await page.waitForTimeout(200);
    await shot("ops-audit.png");

    await openApp("monitor");
    await page.waitForTimeout(500);
    await shot("resource-monitor.png");

    await openApp("controlpanel");
    await page.waitForTimeout(400);
    const secTab = page.locator('button:has-text("Security")').first();
    if (await secTab.count()) await secTab.click();
    await page.waitForTimeout(400);
    await shot("security-panel.png");

    for (const f of EXPECTED_FILES) {
      assert.ok(fs.existsSync(path.join(OUT_DIR, f)), `Missing screenshot: ${f}`);
    }
    console.log(`Captured ${EXPECTED_FILES.length} clean 1440x900 screenshots to ${OUT_DIR}`);
  } catch (err) {
    console.error("[shots] HUB LOGS TAIL:\n" + hubLog.slice(-2000));
    throw err;
  } finally {
    if (browser) await browser.close().catch(() => {});
    hubProc.kill("SIGTERM");
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  console.log(`::error::${String(err?.stack || err).replace(/\n/g, " | ").slice(0, 600)}`);
  process.exit(1);
});
