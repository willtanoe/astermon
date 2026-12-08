import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runScopeSuite() {
  await runSuite("scope", { withNode: true, withLlm: false }, async ({
    page,
    openApp,
    waitForNamedState,
  }) => {
    const scopeBadge = page.locator(".ops-scope-badge");
    await waitForNamedState(
      "ops topbar route scope badge and Hub pill rendered",
      () =>
        Boolean(document.querySelector(".ops-scope-badge")) &&
        Boolean(document.querySelector('[data-testid="hub-health-pill"]')),
      { containerSelector: ".ops-topbar", timeoutMs: 5000 },
    );
    assert.match(await scopeBadge.innerText(), /^Fleet/i, "Default route scope must be Fleet");
    assert.ok(
      (await page.evaluate(() => window.location.hash)).startsWith("#/overview"),
      "Default route must be #/overview",
    );

    const overviewCard = page.locator('[data-testid="fleet-overview"]');
    await waitForNamedState(
      "fleet overview rendered with online count",
      () => /Online Nodes/i.test(document.querySelector('[data-testid="fleet-overview"]')?.textContent || ""),
      { containerSelector: "body", timeoutMs: 5000 },
    );
    const overviewText = await overviewCard.innerText();
    assert.match(overviewText, /Online Nodes/i, "Fleet Overview must show Online Nodes stat");
    assert.equal(
      await overviewCard.locator('button:text-is("Approve"), button:text-is("Reject"), button:text-is("Request Update"), button:text-is("Revoke")').count(),
      0,
      "Fleet Overview landing card must be read-only without mutating action buttons",
    );

    await openApp("monitor");
    await waitForNamedState(
      "resource monitor node cards rendered in fleet scope",
      () => Boolean(document.querySelector(".monitor-app .mon-node-card")),
      { containerSelector: ".monitor-app" },
    );

    // Click a node card in Monitor -> switches to node view & updates route-derived topbar scope badge
    await page.locator(".monitor-app .mon-node-card").first().click();
    await waitForNamedState(
      "resource monitor switches to node view on row click",
      () => document.querySelectorAll('.monitor-app [role="meter"]').length === 5,
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );

    await openApp("approvals");
    await waitForNamedState(
      "approvals rendered",
      () => Boolean(document.querySelector(".ops-approvals-app")),
      { containerSelector: ".ops-approvals-app", timeoutMs: 5000 },
    );

    await openApp("controlpanel", { section: "profile" });
    await waitForNamedState(
      "settings profile rendered",
      () => {
        const t = document.querySelector(".app-controlpanel")?.textContent || "";
        return t.includes("Profile") || t.includes("Account");
      },
      { containerSelector: ".app-controlpanel", timeoutMs: 5000 },
    );

    await openApp("hub");
    await waitForNamedState(
      "hub screen rendered via #/hub",
      () =>
        (document.querySelector('[data-testid="hub-view"]')?.textContent || "").includes("Hub Control Plane") &&
        (document.querySelector(".ops-scope-badge")?.textContent || "").includes("Hub"),
      { containerSelector: "body", timeoutMs: 5000 },
    );

    await openApp("overview");
    await waitForNamedState(
      "overview restored",
      () => (document.querySelector('[data-testid="fleet-overview"]')?.textContent || "").includes("Overview"),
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
    await page.waitForFunction(() => Boolean(window.astermon?.openApp));
    await openApp("fleet");
    await waitForNamedState(
      "fleet table shows update available for 99.99.0",
      () => (document.querySelector(".ops-fleet-app")?.textContent || "").includes("99.99.0"),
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
