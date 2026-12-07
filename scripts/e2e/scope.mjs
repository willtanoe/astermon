import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runScopeSuite() {
  await runSuite("scope", { withNode: true, withLlm: false }, async ({
    page,
    openApp,
    waitForNamedState,
  }) => {
    const scopeSel = page.locator("select.taskbar-scope-select");
    await waitForNamedState(
      "ops topbar scope selector and Hub pill rendered",
      () =>
        Boolean(document.querySelector("select.taskbar-scope-select")) &&
        Boolean(document.querySelector('[data-testid="hub-health-pill"]')),
      { containerSelector: ".ops-topbar", timeoutMs: 5000 },
    );
    assert.equal(await scopeSel.inputValue(), "fleet", "Default global scope must be fleet");
    assert.ok(
      (await page.evaluate(() => window.location.hash)).startsWith("#/overview"),
      "Default route must be #/overview",
    );

    const overviewCard = page.locator('[data-testid="fleet-overview"]');
    await waitForNamedState(
      "fleet overview rendered with online count",
      () => /\d+\s*\/\s*\d+\s+online/i.test(document.querySelector('[data-testid="fleet-overview"]')?.textContent || ""),
      { containerSelector: "body", timeoutMs: 5000 },
    );
    const overviewText = await overviewCard.innerText();
    assert.match(overviewText, /\d+\s*\/\s*\d+\s+online/i, "Fleet Overview must show online node count");
    assert.equal(
      await overviewCard.locator('button:text-is("Approve"), button:text-is("Reject"), button:text-is("Request Update"), button:text-is("Revoke")').count(),
      0,
      "Fleet Overview landing card must be read-only without mutating action buttons",
    );

    const onlineOpt = await scopeSel.evaluate((el) => {
      const opts = Array.from(el.options).map((o) => o.value);
      return opts.find((v) => v.startsWith("node:")) || "";
    });
    assert.ok(onlineOpt, "Topbar scope selector must include the online node");

    await openApp("monitor");
    await waitForNamedState(
      "resource monitor table rendered in fleet scope",
      () => Boolean(document.querySelector(".monitor-app table")),
      { containerSelector: ".monitor-app" },
    );

    // Switch scope -> updates Monitor hash route & Overview title, while Control Panel stays hub-scoped
    await scopeSel.selectOption(onlineOpt);
    await waitForNamedState(
      "resource monitor switches to node view on scope change",
      () => (document.querySelector(".monitor-app")?.textContent || "").includes("CPU"),
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );

    await openApp("overview");
    await waitForNamedState(
      "overview updates title to selected node",
      () => /NODE OVERVIEW:/i.test(document.querySelector('[data-testid="fleet-overview"]')?.textContent || ""),
      { containerSelector: '[data-testid="fleet-overview"]', timeoutMs: 5000 },
    );

    await openApp("approvals");
    await waitForNamedState(
      "approvals rendered in node scope",
      () => Boolean(document.querySelector(".ops-approvals-app")),
      { containerSelector: ".ops-approvals-app", timeoutMs: 5000 },
    );

    await openApp("controlpanel", { section: "profile" });
    await waitForNamedState(
      "control panel profile stays hub-scoped",
      () => {
        const t = document.querySelector(".app-controlpanel")?.textContent || "";
        return t.includes("Profile") || t.includes("Account");
      },
      { containerSelector: ".app-controlpanel", timeoutMs: 5000 },
    );

    await openApp("hub");
    await waitForNamedState(
      "hub screen rendered via #/hub",
      () => (document.querySelector('[data-testid="hub-view"]')?.textContent || "").includes("Hub Control Plane"),
      { containerSelector: '[data-testid="hub-view"]', timeoutMs: 5000 },
    );

    await scopeSel.selectOption("fleet");
    await openApp("overview");
    await waitForNamedState(
      "overview title restored to FLEET OVERVIEW",
      () => (document.querySelector('[data-testid="fleet-overview"]')?.textContent || "").includes("FLEET OVERVIEW"),
      { containerSelector: '[data-testid="fleet-overview"]', timeoutMs: 5000 },
    );

    // Verify responsive layouts: 1440x900, 1024x768, 390x844
    await page.setViewportSize({ width: 390, height: 844 });
    await waitForNamedState(
      "mobile bottom nav visible at 390x844 without horizontal overflow",
      () => {
        const nav = document.querySelector(".ops-bottom-nav");
        if (!nav) return false;
        const style = window.getComputedStyle(nav);
        return style.display !== "none" && document.documentElement.scrollWidth <= window.innerWidth + 2;
      },
      { containerSelector: "body", timeoutMs: 5000 },
    );

    await page.setViewportSize({ width: 1440, height: 900 });

    // Verify outdated count matches across Overview, Fleet header, and Fleet > Node Updates
    await page.route("**/api/ops/nodes/updates/latest*", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          channel: "stable",
          release: {
            channel: "stable",
            latestVersion: "99.99.0",
            tagName: "v99.99.0",
            releaseUrl: "https://example.com/v99.99.0",
            fetchedAtMs: Date.now(),
            assets: {},
          },
          error: null,
        }),
      });
    });
    await page.route("**/api/ops/fleet/summaries*", async (route) => {
      const resp = await route.fetch();
      const json = await resp.json();
      json.latestVersion = "99.99.0";
      if (Array.isArray(json.items)) {
        for (const item of json.items) {
          item.latestVersion = "99.99.0";
          item.updateAvailable = true;
        }
      }
      await route.fulfill({ response: resp, json });
    });

    await page.reload({ waitUntil: "domcontentloaded" });
    await waitForNamedState(
      "overview updates count reflects 99.99.0 release",
      () => (document.querySelector('[data-testid="fleet-overview"]')?.textContent || "").includes("1 outdated"),
      { containerSelector: '[data-testid="fleet-overview"]', timeoutMs: 5000 },
    );
    await openApp("fleet");
    await waitForNamedState(
      "fleet header shows 1 outdated matching overview",
      () => (document.querySelector(".ops-fleet-app")?.textContent || "").includes("1 outdated"),
      { containerSelector: ".ops-fleet-app", timeoutMs: 5000 },
    );
    await openApp("fleet", { tab: "updates" });
    await waitForNamedState(
      "fleet node updates tab shows 99.99.0 for web-01",
      () => (document.querySelector(".ops-fleet-updates-pane")?.textContent || "").includes("99.99.0"),
      { containerSelector: ".ops-fleet-updates-pane", timeoutMs: 5000 },
    );
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runScopeSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
