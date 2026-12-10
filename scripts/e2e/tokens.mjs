import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { NODE_BIN, runSuite } from "./harness.mjs";
import { makeSystemctlShim, nodeEnvWithShim } from "./hermetic.mjs";

export async function runTokensSuite() {
  await runSuite("tokens", { withNode: false, withLlm: false }, async ({
    tmp,
    policyPath,
    baseUrl,
    page,
    openApp,
    waitForNamedState,
    getHubLog,
  }) => {
    await openApp("fleet");
    await waitForNamedState(
      "fleet window rendered for token flow",
      () => Boolean(document.querySelector('.ops-fleet-app button')),
      { containerSelector: ".ops-fleet-app" },
    );
    await page.click('.ops-fleet-app button:has-text("+ Add Node")');
    await waitForNamedState(
      "add node drawer opened",
      () => Boolean(document.querySelector(".ui-drawer .ops-toolbar input[type='text']")),
      { containerSelector: ".ui-drawer" },
    );

    // 1. Create enrollment token for pw-node-01
    await page.fill(".ui-drawer .ops-toolbar input[type='text']", "pw-node-01");
    await page.click('.ui-drawer button:has-text("Create Enrollment Token")');
    await waitForNamedState(
      "install command banner rendered",
      () => Boolean(document.querySelector(".ui-drawer .ops-install-cmd")),
      { containerSelector: ".ui-drawer" },
    );
    const tokenBoxText = await page.locator(".ui-drawer .ops-banner--ok").first().innerText();
    assert.match(tokenBoxText, /expires in/i, "token expiry must be shown");
    const tokMatch = tokenBoxText.match(/enr_[0-9a-f]+/);
    assert.ok(tokMatch, "enrollment token must be displayed");
    const createdTok = tokMatch[0];
    const installCmdText = await page.locator(".ui-drawer .ops-install-cmd").innerText();
    assert.ok(installCmdText.includes(baseUrl), "install command must contain hub URL");
    assert.ok(installCmdText.includes(createdTok), "install command must contain created token");
    assert.equal(/<[A-Z_]+>/.test(installCmdText), false, "install command must have no placeholders");
    await page.click('.ui-drawer button:has-text("Copy Install Command")');
    const clipText = await page.evaluate(() => navigator.clipboard.readText());
    assert.equal(clipText, installCmdText, "Copy Install Command must copy full install text");
    assert.equal(page.url().includes(createdTok), false, "token must never appear in page URL");
    await page.click('.ui-drawer button:has-text("Dismiss")');

    // 2. Create token with --enable-self-update, verify Dismiss clears DOM + logs, and revoke pending token
    await page.fill(".ui-drawer .ops-toolbar input[type='text']", "pw-selfup-01");
    await page.locator('.ui-drawer .ops-toolbar label:has-text("Enable self-update") input[type="checkbox"]').check();
    await page.click('.ui-drawer button:has-text("Create Enrollment Token")');
    await waitForNamedState(
      "self-update install command rendered",
      () => (document.querySelector(".ui-drawer .ops-install-cmd")?.textContent || "").includes("--enable-self-update"),
      { containerSelector: ".ui-drawer" },
    );
    const selfUpBanner = await page.locator(".ui-drawer .ops-banner--ok").first().innerText();
    const selfUpTok = selfUpBanner.match(/enr_[0-9a-f]+/)?.[0];
    assert.ok(selfUpTok, "self-update token must be shown before Dismiss");
    await page.click('.ui-drawer button:has-text("Dismiss")');
    assert.equal(
      /enr_[0-9a-f]+/.test(await page.locator(".ui-drawer").innerText()),
      false,
      "Enrollment token must be cleared from DOM after Dismiss",
    );
    assert.equal(getHubLog().includes(createdTok), false, "createdTok must never appear in server logs");
    assert.equal(getHubLog().includes(selfUpTok), false, "selfUpTok must never appear in server logs");

    await waitForNamedState(
      "pending unused enrollment tokens list rendered",
      () => /Pending Unused Enrollment Tokens/i.test(document.querySelector(".ui-drawer")?.textContent || ""),
      { containerSelector: ".ui-drawer", timeoutMs: 5000 },
    );
    const pendingRow = page.locator('.ui-drawer .ops-fleet-pending-tokens .ops-item-top:has-text("pw-selfup-01")');
    await pendingRow.locator('button:has-text("Revoke")').click();
    await waitForNamedState(
      "revoked pending token removed from list",
      () => !(document.querySelector(".ui-drawer")?.innerText || "").includes("pw-selfup-01"),
      { containerSelector: ".ui-drawer", timeoutMs: 5000 },
    );
    await page.click('.ui-drawer button[aria-label="Close drawer"]');

    // 3. Single-use enroll + reuse rejection + live add-node success state
    const pwTokFile = path.join(tmp, "pw-enr.tok");
    fs.writeFileSync(pwTokFile, createdTok, { mode: 0o600 });
    const pwState1 = path.join(tmp, "pw-state-1");
    const pwState2 = path.join(tmp, "pw-state-2");
    fs.mkdirSync(pwState1, { recursive: true });
    fs.mkdirSync(pwState2, { recursive: true });
    const runEnroll = (stateDir) =>
      new Promise((resolve) => {
        const p = spawn(NODE_BIN, [
          "enroll",
          "--hub-url",
          baseUrl,
          "--token-file",
          pwTokFile,
          "--state-dir",
          stateDir,
        ]);
        let stderr = "";
        p.stderr.on("data", (d) => (stderr += d.toString()));
        p.on("exit", (code) => resolve({ code, stderr }));
      });
    const res1 = await runEnroll(pwState1);
    assert.equal(res1.code, 0, `first enroll must succeed, got stderr: ${res1.stderr}`);
    const res2 = await runEnroll(pwState2);
    assert.notEqual(res2.code, 0, "reused token must be rejected");
    assert.match(res2.stderr, /invalid|used|expired|unauthorized/i, "rejected token must print clear message");

    const pwTokShimBin = path.join(tmp, "fake-bin");
    makeSystemctlShim(pwTokShimBin, path.join(tmp, "fake-systemctl.log"));
    const pwNode1Proc = spawn(NODE_BIN, ["run", "--state-dir", pwState1, "--policy", policyPath], {
      stdio: ["ignore", "pipe", "pipe"],
      env: nodeEnvWithShim(pwTokShimBin),
    });
    try {
      await waitForNamedState(
        "enrolled node pw-node-01 online in Fleet",
        () => {
          const rows = Array.from(document.querySelectorAll(".ops-fleet-app table.ops-fleet-table tbody tr"));
          return rows.some((r) => (r.textContent || "").includes("pw-node-01") && !r.classList.contains("is-dimmed"));
        },
        { containerSelector: ".ops-fleet-app", timeoutMs: 10000 },
      );
    } finally {
      pwNode1Proc.kill("SIGTERM");
    }
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runTokensSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
