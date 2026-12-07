import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runApprovalsSuite() {
  await runSuite("approvals", { withNode: true, withLlm: false }, async ({
    page,
    openApp,
    seedDb,
    waitForNamedState,
  }) => {
    seedDb([
      "now = int(time.time() * 1000)",
      "nid = db.execute('SELECT id FROM nodes LIMIT 1').fetchone()[0]",
      "for i in range(12):",
      "    aid = f'apr_pw_many_{i}'",
      "    ah = hashlib.sha256(aid.encode()).hexdigest()",
      "    db.execute(\"INSERT OR IGNORE INTO approvals (id, run_id, node_id, tool, tool_version, args_json, action_hash, risk_level, requested_by, status, created_at, expires_at) VALUES (?, NULL, ?, 'service.restart', 1, '{\\\"unit\\\":\\\"nginx.service\\\"}', ?, 'high', 1, 'pending', ?, ?)\", (aid, nid, ah, now + i, now + 3600000))",
    ].join("\n"));

    await openApp("approvals");
    await waitForNamedState(
      "approvals list populated with 12 cards",
      () => {
        const apps = document.querySelectorAll(".ops-approvals-app");
        const last = apps[apps.length - 1];
        return Boolean(last && last.querySelectorAll(".ops-cards .ops-card").length >= 10);
      },
      { containerSelector: ".ops-approvals-app" },
    );

    for (const [w, h] of [[800, 560], [1440, 900]]) {
      await page.evaluate(([vw, vh]) => {
        const apps = document.querySelectorAll(".ops-approvals-app");
        const last = apps[apps.length - 1];
        const win = last?.closest(".window");
        if (win instanceof HTMLElement) {
          win.style.left = "0px";
          win.style.top = "0px";
          win.style.width = `${vw}px`;
          win.style.height = `${vh}px`;
          win.style.zIndex = "9999";
        }
        const cards = last?.querySelector(".ops-cards");
        if (cards) cards.scrollTop = 0;
      }, [w, h]);
      const aprMetrics = await page.evaluate(() => {
        const apps = document.querySelectorAll(".ops-approvals-app");
        const cards = apps[apps.length - 1]?.querySelector(".ops-cards");
        return cards ? { scrollHeight: cards.scrollHeight, clientHeight: cards.clientHeight, scrollTop: cards.scrollTop } : null;
      });
      assert.ok(aprMetrics && aprMetrics.scrollHeight > aprMetrics.clientHeight, `Approvals list must overflow at ${w}x${h}`);
      const aprBox = await page.locator(".ops-approvals-app .ops-cards").last().boundingBox();
      assert.ok(aprBox);
      await page.mouse.move(aprBox.x + aprBox.width / 2, aprBox.y + aprBox.height / 2);
      await page.mouse.wheel(0, 300);
      await waitForNamedState(
        `approvals scrolled at ${w}x${h}`,
        () => {
          const apps = document.querySelectorAll(".ops-approvals-app");
          const cards = apps[apps.length - 1]?.querySelector(".ops-cards");
          return (cards?.scrollTop || 0) > 0;
        },
        { containerSelector: ".ops-approvals-app", timeoutMs: 5000 },
      );
    }
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runApprovalsSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
