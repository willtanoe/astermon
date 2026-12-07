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
      "fleet overview landing card rendered",
      () => Boolean(document.querySelector('[data-testid="fleet-overview"]')),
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
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runScopeSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
