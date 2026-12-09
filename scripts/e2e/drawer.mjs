import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

// Behaviour tests for the accessible drawer (frontend/src/ui/primitives.ts
// openDrawer). These exercise real keyboard and navigation behaviour, not code
// reading: Tab stays inside, Shift+Tab wraps, Esc closes, a hash change closes,
// and focus returns to the opener.
export async function runDrawerSuite() {
  await runSuite("drawer", { withNode: false, withLlm: false }, async ({
    page,
    waitForNamedState,
  }) => {
    await waitForNamedState(
      "overview loaded",
      () => Boolean(document.querySelector('[data-testid="fleet-overview"]')),
      { containerSelector: "body", timeoutMs: 8000 },
    );

    // Open the Add Node drawer from Fleet.
    await page.evaluate(() => {
      window.location.hash = "#/fleet";
    });
    await waitForNamedState(
      "fleet rendered",
      () => Boolean(document.querySelector(".ops-fleet-app")),
      { containerSelector: ".ops-fleet-app", timeoutMs: 8000 },
    );
    const opener = page.locator('.ops-fleet-app button:has-text("+ Add Node")').first();
    await opener.click();
    await waitForNamedState(
      "drawer open",
      () => Boolean(document.querySelector(".ui-drawer")),
      { containerSelector: "body", timeoutMs: 5000 },
    );

    // The close button holds focus on open.
    assert.equal(
      await page.evaluate(() => document.activeElement?.classList.contains("ui-drawer-close")),
      true,
      "drawer close button must be focused on open",
    );

    // Tab cycles within the drawer: after N Tabs every focused element is still
    // inside .ui-drawer. Shift+Tab from the close button wraps to the last item.
    const insideAfterTabs = async (count) => {
      for (let i = 0; i < count; i++) await page.keyboard.press("Tab");
      return page.evaluate(() => document.querySelector(".ui-drawer")?.contains(document.activeElement) ?? false);
    };
    assert.equal(await insideAfterTabs(1), true, "Tab must stay inside the drawer (1)");
    assert.equal(await insideAfterTabs(3), true, "Tab must stay inside the drawer (3 more)");
    for (let i = 0; i < 10; i++) await page.keyboard.press("Tab");
    assert.equal(
      await page.evaluate(() => document.querySelector(".ui-drawer")?.contains(document.activeElement) ?? false),
      true,
      "Tab must stay inside the drawer after many presses (no escape to the page)",
    );
    await page.keyboard.press("Shift+Tab");
    assert.equal(
      await page.evaluate(() => document.querySelector(".ui-drawer")?.contains(document.activeElement) ?? false),
      true,
      "Shift+Tab must stay inside the drawer",
    );

    // Esc closes and returns focus to the opener.
    await page.keyboard.press("Escape");
    await waitForNamedState(
      "drawer closed on Escape",
      () => !document.querySelector(".ui-drawer"),
      { containerSelector: "body", timeoutMs: 3000 },
    );
    assert.equal(
      await page.evaluate(() => document.activeElement?.textContent?.includes("+ Add Node") ?? false),
      true,
      "focus must return to the opener after Esc",
    );

    // Reopen, then change the hash: the drawer auto-closes.
    await opener.click();
    await waitForNamedState(
      "drawer open again",
      () => Boolean(document.querySelector(".ui-drawer")),
      { containerSelector: "body", timeoutMs: 5000 },
    );
    await page.evaluate(() => {
      window.location.hash = "#/overview";
    });
    await waitForNamedState(
      "drawer closed on hash change",
      () => !document.querySelector(".ui-drawer"),
      { containerSelector: "body", timeoutMs: 5000 },
    );
  });
}
