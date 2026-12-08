import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { runSuite } from "./harness.mjs";

const VIEWPORTS = [
  { name: "390", width: 390, height: 844 },
  { name: "768", width: 768, height: 1024 },
  { name: "1024", width: 1024, height: 768 },
  { name: "1440", width: 1440, height: 900 },
];

const THEMES = ["light", "dark"];

export async function runLayoutA11ySuite() {
  await runSuite("layout-a11y", { withNode: true, withLlm: false }, async ({
    page,
    waitForNamedState,
  }) => {
    const consoleErrors = [];
    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(msg.text());
    });

    await waitForNamedState(
      "overview loaded",
      () => Boolean(document.querySelector('[data-testid="fleet-overview"]')),
      { containerSelector: "body", timeoutMs: 8000 },
    );

    // Discover online node ID from Fleet for node-detail route
    await page.evaluate(() => {
      window.location.hash = "#/fleet";
    });
    await waitForNamedState(
      "fleet rows rendered",
      () => Boolean(document.querySelector(".ops-fleet-app table.ops-fleet-table tbody tr")),
      { containerSelector: ".ops-fleet-app", timeoutMs: 8000 },
    );
    await page.locator(".ops-fleet-app table.ops-fleet-table tbody tr").first().click();
    await waitForNamedState(
      "node detail opened",
      () => window.location.hash.startsWith("#/nodes/"),
      { containerSelector: "body", timeoutMs: 8000 },
    );
    const nodeBaseHash = await page.evaluate(() => window.location.hash.split("?")[0].replace(/\/(overview|monitor|services|approvals|activity|settings)$/, ""));
    const nodeHash = `${nodeBaseHash}/monitor`;

    const routes = [
      { id: "overview", hash: "#/overview", ready: '[data-testid="fleet-overview"]' },
      { id: "fleet", hash: "#/fleet", ready: ".ops-fleet-app table.ops-fleet-table" },
      { id: "node-detail", hash: nodeBaseHash, ready: ".monitor-app [role='tablist']" },
      { id: "node-monitor", hash: nodeHash, ready: '.monitor-app [role="meter"]' },
      { id: "hub", hash: "#/hub", ready: '[data-testid="hub-view"] .ui-card' },
      { id: "agent", hash: "#/agent", ready: ".ops-agent-app .ops-composer-bar" },
      { id: "approvals", hash: "#/approvals", ready: ".ops-approvals-app" },
      { id: "audit", hash: "#/audit", ready: ".ops-audit-app table" },
      { id: "settings", hash: "#/settings/profile", ready: ".app-controlpanel" },
    ];

    const saveShots = process.env.ASTERMON_SAVE_SCREENSHOTS === "1";
    const here = path.dirname(fileURLToPath(import.meta.url));
    const shotsDir = path.resolve(here, "../../docs/reports/ux/screenshots");
    if (saveShots) fs.mkdirSync(shotsDir, { recursive: true });

    for (const theme of THEMES) {
      await page.evaluate((t) => {
        document.documentElement.dataset.theme = t;
      }, theme);

      for (const vp of VIEWPORTS) {
        await page.setViewportSize({ width: vp.width, height: vp.height });

        for (const route of routes) {
          await page.evaluate((h) => {
            window.location.hash = h;
          }, route.hash);
          await page.waitForSelector(route.ready, { timeout: 8000 });
          await page.waitForTimeout(220);
          await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));

          const audit = await page.evaluate(() => {
            const parseRgba = (str) => {
              const m = str.match(/rgba?\((\d+),\s*(\d+),\s*(\d+)(?:,\s*([\d.]+))?\)/);
              if (!m) return null;
              const a = m[4] !== undefined ? Number(m[4]) : 1;
              return { rgb: [Number(m[1]), Number(m[2]), Number(m[3])], a };
            };
            const effectiveBg = (el) => {
              let cur = el;
              while (cur) {
                const parsed = parseRgba(getComputedStyle(cur).backgroundColor);
                if (parsed && parsed.a > 0.1) return parsed.rgb;
                cur = cur.parentElement;
              }
              return [255, 255, 255];
            };
            const relLum = ([r, g, b]) => {
              const f = (c) => {
                const s = c / 255;
                return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
              };
              return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
            };
            const contrast = (c1, c2) => {
              const l1 = relLum(c1);
              const l2 = relLum(c2);
              return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
            };

            const overflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
            const titleEl = document.querySelector(".ui-page-title, h1, h2");
            const titleBg = effectiveBg(titleEl);
            const titleRgb = titleEl ? parseRgba(getComputedStyle(titleEl).color)?.rgb : null;
            const titleContrast = titleRgb ? contrast(titleRgb, titleBg) : 21;

            const arcEl = document.querySelector(".mon-gauge-arc");
            const arcBg = effectiveBg(arcEl);
            const arcRgb = arcEl ? parseRgba(getComputedStyle(arcEl).stroke)?.rgb : null;
            const arcContrast = arcRgb ? contrast(arcRgb, arcBg) : null;

            return { overflow, titleContrast, arcContrast };
          });

          assert.ok(
            audit.overflow <= 0,
            `Horizontal overflow ${audit.overflow}px on ${route.id} (${theme} ${vp.name}px)`,
          );
          assert.ok(
            audit.titleContrast >= 3.0,
            `Heading contrast ${audit.titleContrast.toFixed(2)} < 3.0 on ${route.id} (${theme} ${vp.name}px)`,
          );
          if (audit.arcContrast !== null) {
            assert.ok(
              audit.arcContrast >= 3.0,
              `Gauge arc contrast ${audit.arcContrast.toFixed(2)} < 3.0 on ${route.id} (${theme} ${vp.name}px)`,
            );
          }

          // Keyboard reachability check on desktop 1440px
          if (vp.width === 1440 && theme === "light") {
            await page.keyboard.press("Tab");
            const hasFocus = await page.evaluate(() => {
              const a = document.activeElement;
              return Boolean(a && a !== document.body && getComputedStyle(a).outlineStyle !== "none");
            });
            assert.ok(hasFocus, `Expected visible keyboard focus on ${route.id}`);
          }

          if (saveShots && (vp.width === 1440 || vp.width === 390)) {
            await page.screenshot({
              path: path.join(shotsDir, `${route.id}-${theme}-${vp.name}.png`),
            });
          }
        }
      }
    }

    assert.equal(consoleErrors.length, 0, `Unexpected console errors: ${consoleErrors.join("; ")}`);
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runLayoutA11ySuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
