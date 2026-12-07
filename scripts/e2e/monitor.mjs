import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runMonitorSuite() {
  await runSuite("monitor", { withNode: true, withLlm: false }, async ({
    page,
    openApp,
    seedDb,
    waitForNamedState,
  }) => {
    seedDb([
      "now = int(time.time() * 1000)",
      "db.execute(\"INSERT OR IGNORE INTO nodes (id, label, status, agent_version, supported_tools, last_seen_at, created_at) VALUES ('node_pw_old', 'legacy-node-090', 'enrolled', '0.9.0', '[\\\"overview\\\"]', ?, ?)\", (now - 180000, now - 600000))",
    ].join("\n"));

    await openApp("monitor");
    await waitForNamedState(
      "resource monitor fleet table rendered",
      () => Boolean(document.querySelector(".monitor-app table")),
      { containerSelector: ".monitor-app" },
    );

    // Switch to online node
    const onlineOpt = await page.locator("select.taskbar-scope-select").evaluate((el) => {
      const opts = Array.from(el.options).map((o) => o.value);
      return opts.find((v) => v.startsWith("node:") && !v.includes("old")) || "";
    });
    assert.ok(onlineOpt, "Taskbar scope selector must include online node");
    await page.locator("select.taskbar-scope-select").selectOption(onlineOpt);
    await waitForNamedState(
      "resource monitor switched to node CPU view",
      () => (document.querySelector(".monitor-app")?.textContent || "").includes("CPU"),
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );

    // Switch to old-agent node and verify absent-metric message
    await waitForNamedState(
      "monitor scope dropdown includes node_pw_old",
      () => Boolean(document.querySelector('.monitor-app select.mon-scope-select option[value="node:node_pw_old"]')),
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );
    await page.locator(".monitor-app select.mon-scope-select").selectOption("node:node_pw_old");
    await waitForNamedState(
      "resource monitor shows absent-metric notice for 0.9.0",
      () => (document.querySelector(".monitor-app")?.textContent || "").includes("not reported by this agent version"),
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );
    await page.locator(".monitor-app select.mon-scope-select").selectOption("fleet");

    // Close Monitor and verify polling stops completely
    await page.evaluate(() => {
      document.querySelectorAll('section.window button.win-control[aria-label="Close"]').forEach((b) => {
        if (b instanceof HTMLElement) b.click();
      });
    });
    await waitForNamedState(
      "resource monitor window closed",
      () => !document.querySelector(".monitor-app"),
      { containerSelector: "body", timeoutMs: 5000 },
    );

    const seenUrls = [];
    const onReq = (req) => {
      if (req.url().includes("/api/ops/fleet/summaries") || req.url().includes("/api/monitor")) {
        seenUrls.push(req.url());
      }
    };
    page.on("request", onReq);
    // Intentional observation window (>1000ms Monitor tick) verifying zero polling requests fire after close
    await page.waitForFunction(
      (start) => performance.now() - start >= 2200,
      await page.evaluate(() => performance.now()),
      { timeout: 5000 },
    );
    page.off("request", onReq);
    assert.equal(seenUrls.length, 0, `Polling must stop after Resource Monitor closes (saw ${seenUrls.length} requests: ${seenUrls.join(", ")})`);
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runMonitorSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
