import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runFleetSuite() {
  await runSuite("fleet", { withNode: true, withLlm: false }, async ({
    page,
    openApp,
    seedDb,
    waitForNamedState,
    resizeWindowAndSettle,
    wheelOverContainer,
  }) => {
    await openApp("fleet");
    await waitForNamedState(
      "fleet table and detail rendered",
      () => Boolean(document.querySelector(".ops-fleet-app table.ops-fleet-table tbody tr") && document.querySelector(".ops-fleet-app .ops-fleet-status .ops-card")),
      { containerSelector: ".ops-fleet-app" },
    );

    // Part 0 Item 4a: Primary node row visible without scrolling at 800x560 and 1440x900 (fresh open at scrollTop=0)
    for (const [w, h] of [[800, 560], [1440, 900]]) {
      await resizeWindowAndSettle(".ops-fleet-app", { left: 0, top: 0, width: w, height: h });
      const vis = await page.evaluate(() => {
        const app = document.querySelector(".ops-fleet-app");
        const row = document.querySelector(".ops-fleet-app table.ops-fleet-table tbody tr");
        if (!app || !row) return null;
        const ar = app.getBoundingClientRect();
        const rr = row.getBoundingClientRect();
        return { scrollTop: app.scrollTop, rowTop: rr.top, rowBottom: rr.bottom, appTop: ar.top, appBottom: ar.bottom };
      });
      assert.ok(vis && vis.scrollTop === 0, `Fleet must start at scrollTop=0 at ${w}x${h}`);
      assert.ok(vis.rowTop >= vis.appTop - 2 && vis.rowBottom <= vis.appBottom + 2, `Fleet primary node row must be visible without scrolling at ${w}x${h}`);
    }

    // Part 0: Window scrolling at 750x520
    await resizeWindowAndSettle(".ops-workspace", { left: 16, top: 16, width: 750, height: 520 });
    await waitForNamedState(
      "fleet overflows at 750x520",
      () => {
        const el = document.querySelector(".ops-workspace");
        return Boolean(el && el.scrollHeight > el.clientHeight);
      },
      { containerSelector: ".ops-workspace", timeoutMs: 5000 },
    );
    await wheelOverContainer(".ops-workspace", 400, { targetChildSelector: ".ops-fleet-summary", avoidNestedSelector: ".ops-table-wrap" });
    await waitForNamedState(
      "fleet wheel scroll updates scrollTop",
      () => {
        const el = document.querySelector(".ops-workspace");
        return Boolean(el && el.scrollTop > 0);
      },
      { containerSelector: ".ops-workspace", timeoutMs: 5000 },
    );
    await page.evaluate(() => {
      const el = document.querySelector(".ops-workspace");
      if (el instanceof HTMLElement) el.scrollTo({ top: 0, behavior: "instant" });
    });
    await page.click(".ops-fleet-app .ops-fleet-count-btn:first-child");
    await page.keyboard.press("PageDown");
    await page.keyboard.press("End");
    await waitForNamedState(
      "fleet keyboard End reaches bottom",
      () => {
        const el = document.querySelector(".ops-workspace");
        if (!el || el.scrollTop <= 0) return false;
        const cards = el.querySelectorAll(".ops-cards .ops-card");
        const last = cards[cards.length - 1] || el.lastElementChild;
        if (!last) return false;
        const r = last.getBoundingClientRect();
        const wr = el.getBoundingClientRect();
        return r.bottom <= wr.bottom + 2 && r.top >= wr.top - 2;
      },
      { containerSelector: ".ops-workspace", timeoutMs: 5000 },
    );

    // Seed 8 offline nodes + 1 old-agent 0.9.0 node
    seedDb([
      "now = int(time.time() * 1000)",
      "for i in range(8):",
      "    enid = f'node_pw_extra_{i}'",
      "    db.execute(\"INSERT OR IGNORE INTO nodes (id, label, status, agent_version, supported_tools, last_seen_at, created_at) VALUES (?, ?, 'enrolled', '0.10.1', '[]', ?, ?)\", (enid, f'extra-node-{i}', now - 120000, now - 300000))",
      "db.execute(\"INSERT OR IGNORE INTO nodes (id, label, status, agent_version, supported_tools, last_seen_at, created_at) VALUES ('node_pw_old', 'legacy-node-090', 'enrolled', '0.9.0', '[\\\"overview\\\"]', ?, ?)\", (now - 180000, now - 600000))",
    ].join("\n"));

    await page.locator('.ops-fleet-app .ops-toolbar button:has-text("Refresh")').click();
    await waitForNamedState(
      "fleet table populated with seeded nodes",
      () => document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr").length >= 10,
      { containerSelector: ".ops-fleet-app" },
    );

    // Part 0 Item 4b + real-world wheel over table row, table header, and node detail at 800x560 and 1440x900
    for (const [w, h] of [[800, 560], [1440, 900]]) {
      await resizeWindowAndSettle(".ops-workspace", { left: 0, top: 0, width: w, height: h });
      await waitForNamedState(
        `fleet overflows with 9+ nodes at ${w}x${h}`,
        () => {
          const app = document.querySelector(".ops-workspace");
          return Boolean(
            app &&
            document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr").length >= 10 &&
            app.scrollHeight > app.clientHeight,
          );
        },
        { containerSelector: ".ops-workspace", timeoutMs: 5000 },
      );

      for (const [label, targetSel] of [
        ["table body row", ".ops-fleet-app table.ops-fleet-table tbody tr"],
        ["table header", ".ops-fleet-app table.ops-fleet-table thead th"],
      ]) {
        await page.evaluate(() => {
          const app = document.querySelector(".ops-workspace");
          if (app instanceof HTMLElement) app.scrollTo({ top: 0, behavior: "instant" });
        });
        const hit = await page.evaluate((sel) => {
          const app = document.querySelector(".ops-workspace");
          const target = document.querySelector(sel);
          if (!(app instanceof HTMLElement) || !(target instanceof HTMLElement)) return { ok: false, reason: "missing" };
          const r = target.getBoundingClientRect();
          const px = r.left + Math.min(40, r.width / 2);
          const py = r.top + r.height / 2;
          const elAt = document.elementFromPoint(px, py);
          return {
            ok: Boolean(elAt && target.contains(elAt)),
            px,
            py,
            hitTag: elAt?.tagName || null,
            hitClass: elAt instanceof HTMLElement ? elAt.className : null,
          };
        }, targetSel);
        assert.ok(hit.ok, `elementFromPoint failed for ${label} at ${w}x${h}: ${JSON.stringify(hit)}`);
        await page.mouse.move(hit.px, hit.py);
        await page.mouse.wheel(0, 400);
        await waitForNamedState(
          `wheel over ${label} scrolls .ops-workspace at ${w}x${h}`,
          () => (document.querySelector(".ops-workspace")?.scrollTop || 0) > 0,
          { containerSelector: ".ops-workspace", timeoutMs: 5000 },
        );
      }

      // Wheel over node detail panel (.ops-fleet-status)
      const detailState = await page.evaluate(() => {
        const app = document.querySelector(".ops-workspace");
        const detail = document.querySelector(".ops-fleet-app .ops-fleet-status");
        if (!(app instanceof HTMLElement) || !(detail instanceof HTMLElement)) return { ok: false, reason: "missing" };
        // Start at top if detail is already visible, else scroll only enough to bring detail's top into view while leaving room below
        app.scrollTo({ top: 0, behavior: "instant" });
        let ar = app.getBoundingClientRect();
        let r = detail.getBoundingClientRect();
        if (r.top + 48 > ar.bottom - 16) {
          const maxScrollWithRoom = Math.max(0, app.scrollHeight - app.clientHeight - 120);
          app.scrollTo({ top: Math.min(maxScrollWithRoom, Math.max(0, detail.offsetTop - 120)), behavior: "instant" });
          ar = app.getBoundingClientRect();
          r = detail.getBoundingClientRect();
        }
        const prev = app.scrollTop;
        const px = r.left + Math.min(80, r.width / 2);
        const py = Math.max(ar.top + 8, Math.min(ar.bottom - 8, r.top + 48));
        const elAt = document.elementFromPoint(px, py);
        return {
          ok: Boolean(elAt && detail.contains(elAt)) && prev + app.clientHeight < app.scrollHeight,
          px,
          py,
          prev,
          scrollHeight: app.scrollHeight,
          clientHeight: app.clientHeight,
          hitTag: elAt?.tagName || null,
        };
      });
      assert.ok(detailState.ok, `elementFromPoint/room failed for node detail at ${w}x${h}: ${JSON.stringify(detailState)}`);
      await page.mouse.move(detailState.px, detailState.py);
      await page.mouse.wheel(0, 400);
      await waitForNamedState(
        `wheel over node detail scrolls .ops-workspace at ${w}x${h}`,
        (prev) => (document.querySelector(".ops-workspace")?.scrollTop || 0) > prev,
        { containerSelector: ".ops-workspace", arg: detailState.prev, timeoutMs: 5000 },
      );

      // Keyboard scroll after clicking a table row
      await page.evaluate(() => {
        const app = document.querySelector(".ops-workspace");
        if (app instanceof HTMLElement) app.scrollTo({ top: 0, behavior: "instant" });
      });
      await page.locator(".ops-fleet-app table.ops-fleet-table tbody tr").first().click();
      await page.keyboard.press("End");
      await waitForNamedState(
        `keyboard End after clicking row scrolls .ops-workspace at ${w}x${h}`,
        () => {
          const app = document.querySelector(".ops-workspace");
          return Boolean(app && app.scrollTop > 0 && app.scrollTop + app.clientHeight >= app.scrollHeight - 4);
        },
        { containerSelector: ".ops-workspace", timeoutMs: 5000 },
      );
    }

    // Part 0 Item 5: Focus outline, input typing, ? shortcut -> modal -> Escape, text selection
    await page.evaluate(() => {
      const app = document.querySelector(".ops-workspace");
      if (app instanceof HTMLElement) app.scrollTo({ top: 0, behavior: "instant" });
    });
    await page.click(".ops-fleet-app .ops-fleet-count-btn:first-child");
    await page.keyboard.press("Tab");
    const focusInfo = await page.evaluate(() => {
      const active = document.activeElement;
      const app = document.querySelector(".ops-fleet-app");
      const cs = active ? getComputedStyle(active) : null;
      const appCs = app ? getComputedStyle(app) : null;
      return { tag: active?.tagName, outlineStyle: cs?.outlineStyle, userSelect: appCs?.userSelect };
    });
    assert.notEqual(focusInfo.outlineStyle, "none", "Keyboard-tabbed control must show focus outline");
    assert.equal(focusInfo.userSelect, "text", "Window body must allow text selection");
    await page.fill(".ops-fleet-app input", "focus-test-label");
    assert.equal(await page.inputValue(".ops-fleet-app input"), "focus-test-label");
    await page.click(".ops-fleet-app .ops-fleet-count-btn:first-child");
    await page.keyboard.press("?");
    await waitForNamedState(
      "shortcuts modal opened",
      () => Boolean(document.querySelector(".modal")),
      { containerSelector: "body", timeoutMs: 5000 },
    );
    await page.keyboard.press("Escape");
    await waitForNamedState(
      "shortcuts modal closed",
      () => !document.querySelector(".modal"),
      { containerSelector: "body", timeoutMs: 5000 },
    );

    // Part C: No update buttons in Fleet, offline dimmed rows, filters, sorting, 5 tabs + 0.9.0 absent state, rename, revoke confirmation
    assert.equal(await page.locator('.ops-fleet-app button:has-text("Request Update")').count(), 0);
    assert.ok((await page.locator(".ops-fleet-app table.ops-fleet-table tbody tr.is-dimmed").count()) >= 8);
    await page.click('.ops-fleet-app .ops-fleet-count-btn:has-text("Offline")');
    await waitForNamedState(
      "fleet filtered to offline nodes",
      () => document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr.is-dimmed").length >= 8,
      { containerSelector: ".ops-fleet-app", timeoutMs: 5000 },
    );
    await page.click('.ops-fleet-app .ops-fleet-count-btn:has-text("All")');
    await waitForNamedState(
      "fleet restored to all nodes",
      () => document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr").length >= 10,
      { containerSelector: ".ops-fleet-app", timeoutMs: 5000 },
    );

    const firstBeforeSort = await page.locator(".ops-fleet-app table.ops-fleet-table tbody tr").first().innerText();
    await page.click('.ops-fleet-app table.ops-fleet-table thead th button:has-text("Label")');
    const firstAfterSort = await page.locator(".ops-fleet-app table.ops-fleet-table tbody tr").first().innerText();
    assert.notEqual(firstBeforeSort, firstAfterSort, "Clicking Label header must sort Fleet table");

    await page.locator('.ops-fleet-app table.ops-fleet-table tbody tr:has-text("legacy-node-090")').click();
    for (const tabLabel of ["Overview", "Resources", "Services", "Activity", "Policy"]) {
      await page.click(`.ops-fleet-app .ops-fleet-status button:has-text("${tabLabel}")`);
    }
    await page.click('.ops-fleet-app .ops-fleet-status button:has-text("Overview")');
    assert.ok((await page.locator(".ops-fleet-app .ops-fleet-status").innerText()).includes("not reported by this agent version"));

    const extra0Row = page.locator('.ops-fleet-app table.ops-fleet-table tbody tr:has-text("extra-node-0")');
    await extra0Row.locator('button:has-text("Rename")').click();
    await page.fill('.ops-fleet-app input[value="extra-node-0"], .ops-fleet-app .ops-banner input[type="text"]', "extra-node-0-renamed");
    await page.click('.ops-fleet-app .ops-banner button:has-text("Save")');
    await waitForNamedState(
      "renamed node visible in fleet table",
      () => (document.querySelector(".ops-fleet-app table.ops-fleet-table")?.innerText || "").includes("extra-node-0-renamed"),
      { containerSelector: ".ops-fleet-app", timeoutMs: 5000 },
    );

    const extra1Row = page.locator('.ops-fleet-app table.ops-fleet-table tbody tr:has-text("extra-node-1")');
    await extra1Row.locator('button:has-text("Revoke")').click();
    const revokeConfirmText = await page.locator(".ops-fleet-app .ops-fleet-dialogs .ops-banner").innerText();
    assert.ok(revokeConfirmText.includes("extra-node-1"), `Revoke confirmation must name node: ${revokeConfirmText}`);
    await page.click('.ops-fleet-app .ops-banner button:has-text("Confirm Revoke")');
    await waitForNamedState(
      "revoked node removed from fleet table",
      () => !(document.querySelector(".ops-fleet-app table.ops-fleet-table")?.innerText || "").includes("extra-node-1"),
      { containerSelector: ".ops-fleet-app", timeoutMs: 5000 },
    );
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runFleetSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
