import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runAuditSuite() {
  await runSuite("audit", { withNode: true, withLlm: false }, async ({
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
      "prev = 'GENESIS'",
      "for i in range(1, 20):",
      "    h = hashlib.sha256(f'{prev}:{i}'.encode()).hexdigest()",
      "    db.execute(\"INSERT OR IGNORE INTO ops_audit (seq, ts, user_id, run_id, node_id, tool, action_hash, approval_id, event_type, status, summary, prev_hash, hash) VALUES (?, ?, 1, NULL, ?, 'node_overview', ?, NULL, 'tool.exec', 'ok', ?, ?, ?)\", (i, now + i, nid, h, f'Audit row {i}', prev, h))",
      "    prev = h",
    ].join("\n"));

    await openApp("audit");
    await waitForNamedState(
      "audit table populated",
      () => document.querySelectorAll(".ops-audit-app table tbody tr").length >= 10,
      { containerSelector: ".ops-audit-app" },
    );

    await resizeWindowAndSettle(".ops-audit-app", { left: 24, top: 24, width: 750, height: 220 });
    const auditInitial = await page.evaluate(() => {
      const apps = document.querySelectorAll(".ops-audit-app");
      const body = apps[apps.length - 1];
      const wrap = body?.querySelector(".ops-table-wrap");
      const cs = body ? getComputedStyle(body) : null;
      return body && wrap
        ? { overflowY: cs?.overflowY, scrollHeight: wrap.scrollHeight, clientHeight: wrap.clientHeight }
        : null;
    });
    assert.ok(auditInitial, "Audit window body and table wrap must exist");
    assert.notEqual(auditInitial.overflowY, "hidden", "Audit .win-body must not clip with overflow: hidden");
    assert.ok(auditInitial.scrollHeight > auditInitial.clientHeight, "Audit table wrap must overflow at 750x220");

    await wheelOverContainer(".ops-audit-app .ops-table-wrap", 200, { fromBottom: null, requireLast: true });
    await waitForNamedState(
      "audit wheel scroll updates scrollTop",
      () => {
        const apps = document.querySelectorAll(".ops-audit-app");
        const wrap = apps[apps.length - 1]?.querySelector(".ops-table-wrap");
        return Boolean(wrap && wrap.scrollTop > 0);
      },
      { containerSelector: ".ops-audit-app", timeoutMs: 5000 },
    );

    await page.evaluate(() => {
      const apps = document.querySelectorAll(".ops-audit-app");
      const wrap = apps[apps.length - 1]?.querySelector(".ops-table-wrap");
      if (wrap) wrap.scrollTop = 0;
    });
    await page.locator(".ops-audit-app table thead").last().click();
    await page.keyboard.press("PageDown");
    await waitForNamedState(
      "audit keyboard PageDown updates scrollTop",
      () => {
        const apps = document.querySelectorAll(".ops-audit-app");
        const wrap = apps[apps.length - 1]?.querySelector(".ops-table-wrap");
        return Boolean(wrap && wrap.scrollTop > 0);
      },
      { containerSelector: ".ops-audit-app", timeoutMs: 5000 },
    );
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runAuditSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
