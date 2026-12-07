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
      "taskbar scope selector rendered",
      () => Boolean(document.querySelector("select.taskbar-scope-select")),
      { containerSelector: ".taskbar", timeoutMs: 5000 },
    );
    assert.equal(await scopeSel.inputValue(), "fleet", "Default global scope must be fleet");

    const overviewCard = page.locator('[data-testid="fleet-overview"]');
    await waitForNamedState(
      "fleet overview window rendered with online count",
      () => /\d+\s+online/i.test(document.querySelector('[data-testid="fleet-overview"]')?.textContent || ""),
      { containerSelector: "body", timeoutMs: 5000 },
    );
    const overviewText = await overviewCard.innerText();
    assert.match(overviewText, /\d+\s+online/i, "Fleet Overview must show online node count");
    assert.equal(
      await overviewCard.locator('button:text-is("Approve"), button:text-is("Reject"), button:text-is("Request Update"), button:text-is("Revoke")').count(),
      0,
      "Fleet Overview landing card must be read-only without mutating action buttons",
    );

    const onlineOpt = await scopeSel.evaluate((el) => {
      const opts = Array.from(el.options).map((o) => o.value);
      return opts.find((v) => v.startsWith("node:")) || "";
    });
    assert.ok(onlineOpt, "Taskbar scope selector must include the online node");

    await openApp("monitor");
    await waitForNamedState(
      "resource monitor table rendered in fleet scope",
      () => Boolean(document.querySelector(".monitor-app table")),
      { containerSelector: ".monitor-app" },
    );

    // Switch scope -> updates Resource Monitor, Fleet Overview, and Approvals, while Control Panel > Profile stays hub-scoped
    await scopeSel.selectOption(onlineOpt);
    await waitForNamedState(
      "resource monitor switches to node view on scope change",
      () => (document.querySelector(".monitor-app")?.textContent || "").includes("CPU"),
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );
    await waitForNamedState(
      "fleet overview updates title to selected node",
      () => /Fleet Overview \(/.test(document.querySelector('[data-testid="fleet-overview"]')?.textContent || ""),
      { containerSelector: '[data-testid="fleet-overview"]', timeoutMs: 5000 },
    );

    await openApp("approvals");
    await waitForNamedState(
      "approvals window rendered in node scope",
      () => Boolean(document.querySelector(".ops-approvals-app")),
      { containerSelector: ".ops-approvals-app", timeoutMs: 5000 },
    );

    await openApp("controlpanel");
    await waitForNamedState(
      "control panel profile stays hub-scoped",
      () => {
        const t = document.querySelector(".app-controlpanel")?.textContent || "";
        return t.includes("Profile") || t.includes("Account");
      },
      { containerSelector: ".app-controlpanel", timeoutMs: 5000 },
    );

    await scopeSel.selectOption("fleet");
    await waitForNamedState(
      "fleet overview title restored to Fleet Overview",
      () => (document.querySelector('[data-testid="fleet-overview"] .fleet-overview-title')?.textContent || "").trim() === "Fleet Overview",
      { containerSelector: '[data-testid="fleet-overview"]', timeoutMs: 5000 },
    );

    // 2. Verify Fleet Overview is a real window with no overlap at 1440x900 and 800x560
    const assertNoOverlap = async (label) => {
      const ov = await page.evaluate(() => {
        const win = document.querySelector('section.window[data-app-id="overview"]');
        if (!(win instanceof HTMLElement)) return { ok: false, reason: "overview window missing" };
        const wr = win.getBoundingClientRect();
        const eps = 1;
        const collides = (r) =>
          wr.left < r.right - eps &&
          r.left < wr.right - eps &&
          wr.top < r.bottom - eps &&
          r.top < wr.bottom - eps;
        for (const el of document.querySelectorAll(".desktop-icon, .widget-card")) {
          const r = el.getBoundingClientRect();
          if (r.width > 0 && r.height > 0 && collides(r)) {
            return { ok: false, reason: `overlaps ${el.className}`, wr, r };
          }
        }
        return { ok: true, wr };
      });
      assert.ok(ov.ok, `${label}: ${ov.reason || "overlap"} wr=${JSON.stringify(ov.wr)} r=${JSON.stringify(ov.r)}`);
    };

    await assertNoOverlap("1440x900 first load");

    // Drag, minimize, restore, close, verify closed persistence across reload, reopen from Launcher
    // Bring overview window to front before dragging
    const taskbarBtn = page.locator("button.taskbar-app", { hasText: "Fleet Overview" }).first();
    await taskbarBtn.click();
    const winLoc = page.locator('section.window[data-app-id="overview"]');
    const titlebar = winLoc.locator(".win-titlebar");
    const beforeBox = await winLoc.boundingBox();
    assert.ok(beforeBox, "overview window boundingBox must exist");
    const tbBox = await titlebar.boundingBox();
    assert.ok(tbBox, "overview titlebar boundingBox must exist");
    await page.mouse.move(tbBox.x + tbBox.width / 2, tbBox.y + tbBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(tbBox.x + tbBox.width / 2 + 40, tbBox.y + tbBox.height / 2 + 30, { steps: 5 });
    await page.mouse.up();
    const afterDrag = await winLoc.boundingBox();
    assert.ok(afterDrag && (Math.abs(afterDrag.x - beforeBox.x) >= 20 || Math.abs(afterDrag.y - beforeBox.y) >= 15), "overview window must move when dragged");

    await winLoc.locator(".win-control-minimize").click();
    await waitForNamedState(
      "overview window minimized",
      () => document.querySelector('section.window[data-app-id="overview"]')?.classList.contains("is-minimized") || false,
      { containerSelector: "body", timeoutMs: 3000 },
    );
    await taskbarBtn.click();
    await waitForNamedState(
      "overview window restored from taskbar",
      () => !document.querySelector('section.window[data-app-id="overview"]')?.classList.contains("is-minimized"),
      { containerSelector: "body", timeoutMs: 3000 },
    );

    await winLoc.locator(".win-control-close").click();
    await waitForNamedState(
      "overview window closed and persisted",
      () => !document.querySelector('section.window[data-app-id="overview"]') && localStorage.getItem("astermon:overview-closed:v1") === "1",
      { containerSelector: "body", timeoutMs: 3000 },
    );

    await page.reload({ waitUntil: "domcontentloaded" });
    await waitForNamedState(
      "taskbar rendered after reload with overview staying closed",
      () => Boolean(document.querySelector("select.taskbar-scope-select")),
      { containerSelector: ".taskbar", timeoutMs: 5000 },
    );
    await page.waitForTimeout(250);
    assert.equal(await page.locator('section.window[data-app-id="overview"]').count(), 0, "overview must stay closed across reload");

    // Reopen from Launcher
    await openApp("launcher");
    await waitForNamedState(
      "launcher rendered with Fleet Overview entry",
      () => Array.from(document.querySelectorAll(".launcher-grid .launcher-tile")).some((el) => (el.textContent || "").includes("Fleet Overview")),
      { containerSelector: 'section.window[data-app-id="launcher"]', timeoutMs: 5000 },
    );
    await page.locator(".launcher-grid .launcher-tile").filter({ hasText: "Fleet Overview" }).first().click();
    await waitForNamedState(
      "overview reopened from launcher",
      () => Boolean(document.querySelector('section.window[data-app-id="overview"] [data-testid="fleet-overview"]')),
      { containerSelector: "body", timeoutMs: 5000 },
    );

    // Check 800x560 first-load: desktop icons and widgets must remain uncovered (overview does not auto-open in mobile/compact mode)
    const emptySessionSaved = page.waitForResponse(
      (r) =>
        r.url().includes("/api/desktop/session") &&
        r.request().method() === "PUT" &&
        (r.request().postData() || "").includes('"windows":[]'),
      { timeout: 5000 },
    ).catch(() => null);
    for (const appId of ["overview", "launcher", "controlpanel", "approvals", "monitor"]) {
      const closeBtn = page.locator(`section.window[data-app-id="${appId}"] .win-control-close`);
      if (await closeBtn.count()) await closeBtn.first().click();
    }
    await emptySessionSaved;
    await page.setViewportSize({ width: 800, height: 560 });
    await page.evaluate(() => localStorage.removeItem("astermon:overview-closed:v1"));
    await page.reload({ waitUntil: "domcontentloaded" });
    await waitForNamedState(
      "desktop icons rendered at 800x560",
      () => document.querySelectorAll(".desktop-icon").length > 0,
      { containerSelector: ".desktop-icons", timeoutMs: 5000 },
    );
    await page.waitForTimeout(200);
    assert.equal(await page.locator('section.window[data-app-id="overview"]').count(), 0, "overview must not auto-open and cover icons at 800x560");

    // Verify outdated count matches across Fleet Overview, Fleet header, and Control Panel > Updates
    await page.setViewportSize({ width: 1440, height: 900 });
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
      "overview auto-opened at 1440x900",
      () => /\d+\s+online/i.test(document.querySelector('[data-testid="fleet-overview"]')?.textContent || ""),
      { containerSelector: "body", timeoutMs: 5000 },
    );
    await page.locator('[data-testid="fleet-overview"] button:text-is("Refresh")').click();
    await waitForNamedState(
      "overview updates count reflects 99.99.0 release",
      () => (document.querySelector('[data-testid="fleet-overview"]')?.textContent || "").includes("1 updates"),
      { containerSelector: '[data-testid="fleet-overview"]', timeoutMs: 5000 },
    );
    await openApp("fleet");
    await waitForNamedState(
      "fleet header shows 1 outdated matching overview",
      () => (document.querySelector(".ops-fleet-app")?.textContent || "").includes("1 outdated"),
      { containerSelector: ".ops-fleet-app", timeoutMs: 5000 },
    );
    await openApp("controlpanel", { section: "updates" });
    await waitForNamedState(
      "control panel updates shows 99.99.0 for web-01",
      () => (document.querySelector(".app-controlpanel")?.textContent || "").includes("99.99.0"),
      { containerSelector: ".app-controlpanel", timeoutMs: 5000 },
    );
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runScopeSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
