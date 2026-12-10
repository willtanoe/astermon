import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runOpsAgentSuite() {
  await runSuite("ops-agent", { withNode: true, withLlm: true }, async ({
    page,
    openApp,
    seedDb,
    restartHub,
    waitForNamedState,
    resizeWindowAndSettle,
    wheelOverContainer,
    getNavigations,
    navAfterLogin,
    getFakeSystemctlLog,
  }) => {
    await openApp("agent");
    await waitForNamedState(
      "ops agent window rendered",
      () => Boolean(document.querySelector(".ops-agent-app")),
      { containerSelector: ".ops-agent-app" },
    );

    // Single-instance check
    await openApp("agent");
    assert.equal(await page.locator(".ops-agent-app").count(), 1, "Ops Agent must be single-instance");

    await waitForNamedState(
      "ops agent scope options populated",
      () => document.querySelectorAll(".ops-scope-bar select option").length >= 1,
      { containerSelector: ".ops-agent-app" },
    );

    // Read prompt -> updates live without page reload
    await page.fill(".ops-composer-input", "Check overview of web-01");
    await page.press(".ops-composer-input", "Enter");
    await waitForNamedState(
      "ops agent assistant reply rendered",
      () => document.querySelectorAll(".ops-bubble--assistant").length >= 1,
      { containerSelector: ".ops-agent-app", timeoutMs: 15000 },
    );
    assert.equal(getNavigations(), navAfterLogin, "live update must happen without page reload");
    await waitForNamedState(
      "ops agent usage meter updated after run",
      () => /4,623/.test(document.querySelector(".ops-usage-meter")?.textContent || ""),
      { containerSelector: ".ops-agent-app", timeoutMs: 10000 },
    );

    // XSS payload neutralization
    await page.fill(".ops-composer-input", "XSS_PAYLOAD");
    await page.press(".ops-composer-input", "Enter");
    await waitForNamedState(
      "ops agent XSS reply rendered",
      () => document.querySelectorAll(".ops-bubble--assistant").length >= 2,
      { containerSelector: ".ops-agent-app", timeoutMs: 15000 },
    );
    assert.equal(await page.evaluate(() => window.__xss), undefined, "XSS script must not execute");
    assert.equal(await page.locator(".ops-md script").count(), 0);
    assert.equal(await page.locator(".ops-md img").count(), 0);

    // not_installed -> "not available"
    await page.fill(".ops-composer-input", "NOT_INSTALLED");
    await page.press(".ops-composer-input", "Enter");
    await waitForNamedState(
      "ops agent not_available tool summary rendered",
      () => Array.from(document.querySelectorAll(".ops-tool-summary")).some((el) =>
        (el.textContent || "").includes("not available"),
      ),
      { containerSelector: ".ops-agent-app", timeoutMs: 15000 },
    );

    // Mutate prompt -> inline approval -> Approvals parity -> Approve -> Restarted nginx.service
    await page.fill(".ops-composer-input", "MUTATE_APPROVE");
    await page.press(".ops-composer-input", "Enter");
    await waitForNamedState(
      "ops agent inline approval card rendered",
      () => Boolean(document.querySelector(".ops-inline-approval")),
      { containerSelector: ".ops-agent-app", timeoutMs: 15000 },
    );
    await openApp("approvals");
    await waitForNamedState(
      "approvals window reflects pending inline card",
      () => Boolean(document.querySelector(".ops-approvals-app .ops-card")),
      { containerSelector: ".ops-approvals-app" },
    );
    await openApp("agent");
    await page.locator(".ops-inline-approval button:has-text('Approve')").click();
    await waitForNamedState(
      "ops agent mutated action completed",
      // The mock prefixes this text even on a failed tool call, so require a
      // successful result: no '"ok":false' and no error string in the bubble.
      () =>
        Array.from(document.querySelectorAll(".ops-bubble--assistant")).some((el) => {
          const t = el.textContent || "";
          return t.includes("Restarted nginx.service") && !t.includes('"ok":false') && !t.includes("error");
        }),
      { containerSelector: ".ops-agent-app", timeoutMs: 15000 },
    );

    // Prove the node used the harness systemctl shim, never the host's real one.
    // If PATH injection were removed, the shim log would be empty here and the
    // suite would fail on a machine whose nginx unit does not exist.
    const shimLines = getFakeSystemctlLog().split("\n").filter(Boolean);
    assert.deepEqual(
      shimLines,
      ["restart nginx.service"],
      `node must invoke the shimmed systemctl exactly once for the nginx restart; shim log was: ${JSON.stringify(shimLines)}`,
    );

    // Long conversation scroll + pinned composer at 800x560 and 1440x900
    seedDb([
      "now = int(time.time() * 1000)",
      "cid = db.execute('SELECT id FROM ops_conversations LIMIT 1').fetchone()[0]",
      "nid = db.execute('SELECT id FROM nodes LIMIT 1').fetchone()[0]",
      "for i in range(10):",
      "    rid = f'run_pw_long_{i}'",
      "    db.execute(\"INSERT OR IGNORE INTO ops_runs (id, user_id, conversation_id, node_id, scope_node_ids, prompt, prompt_version, status, model, final_summary, created_at, finished_at) VALUES (?, 1, ?, ?, '[]', ?, 'v1', 'completed', 'deepseek-chat', ?, ?, ?)\", (rid, cid, nid, f'Long conversation turn {i}', f'Detailed diagnostic response line {i}\\n' * 4, now + i, now + i + 1))",
    ].join("\n"));

    await openApp("agent");
    await page.locator(".ops-agent-app .ops-conv-item").first().click();
    await waitForNamedState(
      "ops agent long conversation turns populated",
      () => document.querySelectorAll(".ops-agent-app .ops-chat-turn").length >= 10,
      { containerSelector: ".ops-agent-app" },
    );
    for (const [w, h] of [[800, 560], [1440, 900]]) {
      await resizeWindowAndSettle(".ops-agent-app", { left: 0, top: 0, width: w, height: h });
      const agentMetrics = await page.evaluate(() => {
        const stream = document.querySelector(".ops-agent-app .ops-thread");
        const composer = document.querySelector(".ops-agent-app .ops-composer-input");
        const win = document.querySelector(".ops-workspace");
        if (!stream || !composer || !win) return null;
        const sr = stream.getBoundingClientRect();
        const cr = composer.getBoundingClientRect();
        const wr = win.getBoundingClientRect();
        return {
          streamScrollH: stream.scrollHeight,
          streamClientH: stream.clientHeight,
          streamTop: sr.top,
          streamBottom: sr.bottom,
          composerTop: cr.top,
          composerBottom: cr.bottom,
          winTop: wr.top,
          winBottom: wr.bottom,
        };
      });
      assert.ok(agentMetrics && agentMetrics.streamScrollH > agentMetrics.streamClientH, `Ops Agent stream must overflow at ${w}x${h}`);
      assert.ok(agentMetrics.composerBottom <= agentMetrics.winBottom + 2 && agentMetrics.composerTop >= agentMetrics.winTop, `Ops Agent composer must stay pinned at ${w}x${h}`);
      const beforeScroll = await page.evaluate(() => document.querySelector(".ops-agent-app .ops-thread")?.scrollTop || 0);
      await wheelOverContainer(".ops-agent-app .ops-thread", -300, { fromBottom: null });
      await waitForNamedState(
        `ops agent thread scrolled at ${w}x${h}`,
        (prev) => (document.querySelector(".ops-agent-app .ops-thread")?.scrollTop ?? prev) !== prev,
        { containerSelector: ".ops-agent-app", arg: beforeScroll, timeoutMs: 5000 },
      );
    }

    // Queued/running run recovery after hub restart (plus explicit node online wait)
    seedDb([
      "now = int(time.time() * 1000)",
      "cid = db.execute('SELECT id FROM ops_conversations LIMIT 1').fetchone()[0]",
      "nid = db.execute('SELECT id FROM nodes LIMIT 1').fetchone()[0]",
      "db.execute(\"INSERT INTO ops_runs (id, user_id, conversation_id, node_id, scope_node_ids, prompt, prompt_version, status, model, created_at) VALUES ('run_pw_rec', 1, ?, ?, '[]', 'Restart recovery check', 'v1', 'running', 'deepseek-chat', ?)\", (cid, nid, now))",
    ].join("\n"));
    await restartHub();
    await openApp("agent");
    await waitForNamedState(
      "ops agent shows hub_restarted after restart recovery",
      () => (document.body.innerText || "").includes("hub_restarted"),
      { containerSelector: ".ops-agent-app", timeoutMs: 15000 },
    );
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runOpsAgentSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
