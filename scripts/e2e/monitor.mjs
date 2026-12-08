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

    // Switch to online node via Monitor scope selector
    const onlineOpt = await page.locator(".monitor-app select.mon-scope-select").evaluate((el) => {
      const opts = Array.from(el.options).map((o) => o.value);
      return opts.find((v) => v.startsWith("node:") && !v.includes("old")) || "";
    });
    assert.ok(onlineOpt, "Monitor scope selector must include online node");
    await page.locator(".monitor-app select.mon-scope-select").selectOption(onlineOpt);
    await waitForNamedState(
      "resource monitor switched to node radial gauges",
      () => document.querySelectorAll('.monitor-app [role="meter"]').length === 5,
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );
    const gaugeLabels = await page
      .locator('.monitor-app [role="meter"]')
      .evaluateAll((els) => els.map((el) => el.getAttribute("aria-label") || ""));
    for (const metric of ["CPU:", "Memory:", "Swap:", "Disk:", "Load:"]) {
      assert.ok(
        gaugeLabels.some((lbl) => lbl.startsWith(metric)),
        `Expected radial gauge aria-label starting with ${metric}, got ${JSON.stringify(gaugeLabels)}`,
      );
    }

    // Verify zero horizontal overflow at 390px mobile width
    await page.setViewportSize({ width: 390, height: 844 });
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    const overflowInfo = await page.evaluate(() => {
      const cw = document.documentElement.clientWidth;
      const sw = document.documentElement.scrollWidth;
      const offenders = [];
      for (const el of document.querySelectorAll("*")) {
        const rect = el.getBoundingClientRect();
        if (rect.width > 0 && rect.right > cw + 1) {
          offenders.push(`${el.tagName.toLowerCase()}.${el.className}:right=${Math.round(rect.right)}`);
          if (offenders.length >= 5) break;
        }
      }
      return { overflowPx: sw - cw, offenders };
    });
    assert.ok(
      overflowInfo.overflowPx <= 0,
      `Expected no horizontal overflow at 390px, got ${overflowInfo.overflowPx}px (offenders: ${overflowInfo.offenders.join(", ")})`,
    );
    await page.setViewportSize({ width: 1280, height: 800 });

    // Switch to old-agent node and verify absent-metric / offline gauge handling
    await waitForNamedState(
      "monitor scope dropdown includes node_pw_old",
      () => Boolean(document.querySelector('.monitor-app select.mon-scope-select option[value="node:node_pw_old"]')),
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );
    await page.locator(".monitor-app select.mon-scope-select").selectOption("node:node_pw_old");
    await waitForNamedState(
      "resource monitor shows absent-metric notice or offline gauges for 0.9.0",
      () => {
        const root = document.querySelector(".monitor-app");
        const txt = root?.textContent || "";
        const meters = root?.querySelectorAll('[role="meter"]').length ?? 0;
        return meters === 5 && (txt.includes("not reported by this agent version") || txt.includes("Offline") || txt.includes("agent_too_old"));
      },
      { containerSelector: ".monitor-app", timeoutMs: 5000 },
    );
    await page.locator(".monitor-app select.mon-scope-select").selectOption("fleet");

    // Navigate away from Monitor and verify polling stops completely
    await openApp("overview");
    await waitForNamedState(
      "navigated away from resource monitor",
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
