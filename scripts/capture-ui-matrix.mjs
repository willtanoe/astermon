#!/usr/bin/env node
// Capture the full UI route x viewport x theme screenshot matrix against a
// seeded hub. Used to document the 0.16.0 baseline (before) and the 0.16.1
// result (after). Also emits side-by-side light/dark pairs per route.
//
//   node scripts/capture-ui-matrix.mjs --out docs/reports/ux/screenshots-0.16.1-after
//
// Requires Playwright Chromium (as CI installs it) and a debug/release hub
// binary built with the current frontend dist.

import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { seedDemoHub, seedStaticEntities } from "./e2e/seed-hub.mjs";

const require = createRequire(path.join(process.cwd(), "package.json"));
const { chromium } = require("playwright");

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const args = new Map();
for (let i = 2; i < process.argv.length; i++) {
  const a = process.argv[i];
  if (a.startsWith("--")) {
    const [k, v] = a.slice(2).split("=");
    args.set(k, v ?? "true");
  }
}
const OUT = path.resolve(args.get("out") || path.join(ROOT, "docs/reports/ux/screenshots"));
const PAIR_DIR = path.join(OUT, "theme-pairs");
const VIEWPORTS = [390, 768, 1024, 1440];
const THEMES = ["light", "dark"];

// Route list: each entry is a hash plus a stable label. Every node-detail tab
// that renders distinct content is captured for the live node.
function routesFor(liveNodeId) {
  const node = liveNodeId || "node_db01";
  return [
    ["overview", "#/overview"],
    ["fleet", "#/fleet"],
    ["monitor", "#/monitor"],
    [`node-overview`, `#/nodes/${node}`],
    [`node-monitor`, `#/nodes/${node}/monitor`],
    [`node-services`, `#/nodes/${node}/services`],
    [`node-approvals`, `#/nodes/${node}/approvals`],
    [`node-activity`, `#/nodes/${node}/activity`],
    [`node-settings`, `#/nodes/${node}/settings`],
    ["agent", "#/agent"],
    ["approvals", "#/approvals"],
    ["audit", "#/audit"],
    ["hub", "#/hub"],
    ["settings-profile", "#/settings/profile"],
    ["settings-appearance", "#/settings/appearance"],
    ["settings-users", "#/settings/users"],
    ["settings-alerts", "#/settings/alerts"],
    ["settings-security", "#/settings/security"],
    ["settings-settings", "#/settings/settings"],
    ["settings-logs", "#/settings/logs"],
  ];
}

async function login(page, hub) {
  await page.goto(hub.baseUrl, { waitUntil: "domcontentloaded" });
  await page.waitForSelector('input[name="username"], input[autocomplete="username"]', { timeout: 15000 });
  await page.fill('input[name="username"], input[autocomplete="username"]', hub.username);
  await page.fill('input[type="password"]', hub.password);
  await page.click('button[type="submit"]');
  await page.waitForSelector(".ops-shell", { timeout: 15000 });
  await page.waitForFunction(() => Boolean(window.astermon?.openApp), { timeout: 15000 });
}

async function settle(page) {
  await page.waitForTimeout(350);
  // Wait for skeletons/spinners to clear where present.
  await page
    .waitForFunction(() => !document.querySelector(".ui-skeleton, .spinner, .cp-loading"), { timeout: 4000 })
    .catch(() => {});
  await page.waitForTimeout(200);
}

async function setTheme(context, page, theme) {
  await page.evaluate((t) => {
    window.localStorage.setItem("astermon.theme", t);
  }, theme);
  await page.evaluate((t) => document.documentElement.setAttribute("data-theme", t), theme);
  await page.waitForTimeout(120);
}

async function main() {
  const hub = await seedDemoHub({ llmConfigured: false });
  seedStaticEntities(hub, { liveNodeId: hub.liveNodeId });
  // Warm the fleet status cache so the live node shows disk/telemetry.
  await hub.api("GET", "/api/ops/fleet/summaries?refresh=1").catch(() => {});

  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const dirs = [];
  try {
    // Warm status again after the node has one heartbeat.
    await new Promise((r) => setTimeout(r, 1200));
    await hub.api("GET", "/api/ops/fleet/summaries?refresh=1").catch(() => {});

    const routes = routesFor(hub.liveNodeId);
    for (const theme of THEMES) {
      for (const width of VIEWPORTS) {
        const height = width <= 480 ? 844 : width <= 1024 ? 800 : 900;
        const context = await browser.newContext({ viewport: { width, height } });
        const page = await context.newPage();
        const consoleErrors = [];
        page.on("console", (m) => {
          if (m.type() === "error") consoleErrors.push(m.text());
        });
        page.on("pageerror", (e) => consoleErrors.push(String(e)));
        await login(page, hub);
        await setTheme(context, page, theme);
        await page.evaluate(() => window.location.reload());
        await page.waitForSelector(".ops-shell", { timeout: 15000 });
        await setTheme(context, page, theme);
        for (const [label, hash] of routes) {
          await page.evaluate((h) => {
            window.location.hash = h;
          }, hash);
          await settle(page);
          const file = `${theme}-${width}-${label}.png`;
          const out = path.join(OUT, file);
          fs.mkdirSync(OUT, { recursive: true });
          await page.screenshot({ path: out, fullPage: true });
          dirs.push(out);
        }
        // Drawers and menus: Ops Agent drawer open, Add node drawer, row menu.
        await page.evaluate(() => {
          window.location.hash = "#/fleet";
        });
        await settle(page);
        await page.click('.ops-fleet-app button:has-text("+ Add Node")').catch(() => {});
        await page.waitForTimeout(300);
        await page.screenshot({ path: path.join(OUT, `${theme}-${width}-drawer-add-node.png`), fullPage: false });
        await page.keyboard.press("Escape").catch(() => {});
        await page.waitForTimeout(150);

        const menu = page.locator("button.ui-row-menu-trigger").first();
        if (await menu.count()) {
          await menu.click().catch(() => {});
          await page.waitForTimeout(200);
          await page.screenshot({ path: path.join(OUT, `${theme}-${width}-row-menu.png`), fullPage: false });
          await page.keyboard.press("Escape").catch(() => {});
        }

        if (consoleErrors.length) {
          fs.writeFileSync(
            path.join(OUT, `${theme}-${width}-console-errors.txt`),
            consoleErrors.join("\n"),
          );
        }
        await context.close();
      }
    }

    // Side-by-side theme pairs for the 1440 viewport (and 390 for mobile).
    fs.mkdirSync(PAIR_DIR, { recursive: true });
    for (const [label] of routes) {
      for (const width of [1440, 390]) {
        const light = path.join(OUT, `light-${width}-${label}.png`);
        const dark = path.join(OUT, `dark-${width}-${label}.png`);
        if (fs.existsSync(light) && fs.existsSync(dark)) {
          await makePair(browser, light, dark, path.join(PAIR_DIR, `${label}-${width}.png`));
        }
      }
    }
    console.log(`Captured ${dirs.length} screenshots into ${OUT}`);
  } finally {
    await browser.close().catch(() => {});
    hub.stop();
  }
}

async function makePair(browser, lightPath, darkPath, outPath) {
  const context = await browser.newContext({ viewport: { width: 1200, height: 800 } });
  const page = await context.newPage();
  const toData = (p) => `data:image/png;base64,${fs.readFileSync(p).toString("base64")}`;
  await page.setContent(
    `<html><body style="margin:0;background:#111;font:12px system-ui">
      <div style="display:flex;gap:8px;padding:8px">
        <figure style="margin:0;flex:1"><figcaption style="color:#eee;padding:4px">Light</figcaption><img src="${toData(lightPath)}" style="width:100%;display:block"/></figure>
        <figure style="margin:0;flex:1"><figcaption style="color:#eee;padding:4px">Dark</figcaption><img src="${toData(darkPath)}" style="width:100%;display:block"/></figure>
      </div></body></html>`,
    { waitUntil: "load" },
  );
  await page.screenshot({ path: outPath, fullPage: true });
  await context.close();
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
