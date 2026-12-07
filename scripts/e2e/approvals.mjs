import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runApprovalsSuite() {
  await runSuite("approvals", { withNode: true, withLlm: false }, async ({
    page,
    openApp,
    seedDb,
    waitForNamedState,
    resizeWindowAndSettle,
    wheelOverContainer,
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
      await resizeWindowAndSettle(".ops-workspace", { left: 0, top: 0, width: w, height: h });
      await page.evaluate(() => {
        const ws = document.querySelector(".ops-workspace");
        if (ws instanceof HTMLElement) ws.scrollTo({ top: 0, behavior: "instant" });
      });
      await wheelOverContainer(".ops-workspace", 300, { fromBottom: null, requireLast: false });
      await waitForNamedState(
        `approvals scrolled at ${w}x${h}`,
        () => {
          const ws = document.querySelector(".ops-workspace");
          return (ws?.scrollTop || 0) > 0;
        },
        { containerSelector: ".ops-workspace", timeoutMs: 5000 },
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
