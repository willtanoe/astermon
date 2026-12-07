import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

export async function runControlPanelUpdatesSuite() {
  await runSuite("control-panel-updates", { withNode: false, withLlm: false }, async ({
    page,
    openApp,
    waitForNamedState,
  }) => {
    let latestVersionMock = "0.10.2";
    let rolloutCalls = 0;
    let singleUpdateCalls = 0;
    const mockEligibleSummaries = [
      {
        nodeId: "node_canary",
        label: "canary-01",
        status: "online",
        online: true,
        isLocal: false,
        enrolledAt: Date.now() - 3600000,
        lastSeenAt: Date.now(),
        agentVersion: "0.10.0",
        latestVersion: "0.10.2",
        updateAvailable: true,
        osShort: "AlmaLinux 10",
        kernelShort: "6.12",
        arch: "x86_64",
        cores: 2,
        uptimeSecs: 1000,
        cpuPercent: 10,
        load1: 0.1,
        load5: 0.1,
        load15: 0.1,
        memUsedBytes: 1024,
        memTotalBytes: 4096,
        memUsedPercent: 25,
        swapUsedBytes: 0,
        swapTotalBytes: 0,
        mounts: [],
        maxDiskPercent: 20,
        failedServiceCount: 0,
        allowSelfUpdate: true,
        selfUpdateHelperReady: true,
        mutateEnabled: true,
        allowedToolsCount: 5,
        lastUpdateAt: null,
        lastUpdateStatus: null,
        hubFingerprint: null,
        history: [],
      },
      {
        nodeId: "node_rest",
        label: "web-02",
        status: "online",
        online: true,
        isLocal: false,
        enrolledAt: Date.now() - 3600000,
        lastSeenAt: Date.now(),
        agentVersion: "0.10.0",
        latestVersion: "0.10.2",
        updateAvailable: true,
        osShort: "AlmaLinux 10",
        kernelShort: "6.12",
        arch: "x86_64",
        cores: 2,
        uptimeSecs: 1000,
        cpuPercent: 15,
        load1: 0.2,
        load5: 0.2,
        load15: 0.2,
        memUsedBytes: 1024,
        memTotalBytes: 4096,
        memUsedPercent: 25,
        swapUsedBytes: 0,
        swapTotalBytes: 0,
        mounts: [],
        maxDiskPercent: 20,
        failedServiceCount: 0,
        allowSelfUpdate: true,
        selfUpdateHelperReady: true,
        mutateEnabled: true,
        allowedToolsCount: 5,
        lastUpdateAt: null,
        lastUpdateStatus: null,
        hubFingerprint: null,
        history: [],
      },
      {
        nodeId: "node_blocked",
        label: "blocked-03",
        status: "online",
        online: true,
        isLocal: false,
        enrolledAt: Date.now() - 3600000,
        lastSeenAt: Date.now(),
        agentVersion: "0.10.0",
        latestVersion: "0.10.2",
        updateAvailable: true,
        osShort: "AlmaLinux 10",
        kernelShort: "6.12",
        arch: "x86_64",
        cores: 2,
        uptimeSecs: 1000,
        cpuPercent: 5,
        load1: 0.1,
        load5: 0.1,
        load15: 0.1,
        memUsedBytes: 1024,
        memTotalBytes: 4096,
        memUsedPercent: 25,
        swapUsedBytes: 0,
        swapTotalBytes: 0,
        mounts: [],
        maxDiskPercent: 20,
        failedServiceCount: 0,
        allowSelfUpdate: false,
        selfUpdateHelperReady: false,
        mutateEnabled: false,
        allowedToolsCount: 5,
        lastUpdateAt: null,
        lastUpdateStatus: null,
        hubFingerprint: null,
        history: [],
      },
      {
        nodeId: "node_helper_missing",
        label: "helper-missing-04",
        status: "online",
        online: true,
        isLocal: false,
        enrolledAt: Date.now() - 3600000,
        lastSeenAt: Date.now(),
        agentVersion: "0.10.0",
        latestVersion: "0.10.2",
        updateAvailable: true,
        osShort: "AlmaLinux 10",
        kernelShort: "6.12",
        arch: "x86_64",
        cores: 2,
        uptimeSecs: 1000,
        cpuPercent: 5,
        load1: 0.1,
        load5: 0.1,
        load15: 0.1,
        memUsedBytes: 1024,
        memTotalBytes: 4096,
        memUsedPercent: 25,
        swapUsedBytes: 0,
        swapTotalBytes: 0,
        mounts: [],
        maxDiskPercent: 20,
        failedServiceCount: 0,
        allowSelfUpdate: true,
        selfUpdateHelperReady: false,
        mutateEnabled: false,
        allowedToolsCount: 5,
        lastUpdateAt: null,
        lastUpdateStatus: null,
        hubFingerprint: null,
        history: [],
      },
      {
        nodeId: "node_unknown_0101",
        label: "legacy-0101",
        status: "online",
        online: true,
        isLocal: false,
        enrolledAt: Date.now() - 3600000,
        lastSeenAt: Date.now(),
        agentVersion: "0.10.1",
        latestVersion: "0.10.2",
        updateAvailable: true,
        osShort: "AlmaLinux 10",
        kernelShort: "6.12",
        arch: "x86_64",
        cores: 2,
        uptimeSecs: 1000,
        cpuPercent: 5,
        load1: 0.1,
        load5: 0.1,
        load15: 0.1,
        memUsedBytes: 1024,
        memTotalBytes: 4096,
        memUsedPercent: 25,
        swapUsedBytes: 0,
        swapTotalBytes: 0,
        mounts: [],
        maxDiskPercent: 20,
        failedServiceCount: 0,
        allowSelfUpdate: true,
        selfUpdateHelperReady: null,
        mutateEnabled: false,
        allowedToolsCount: 5,
        lastUpdateAt: null,
        lastUpdateStatus: null,
        hubFingerprint: null,
        history: [],
      },
    ];

    await page.route("**/api/ops/fleet/summaries*", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          items: mockEligibleSummaries,
          hubVersion: "0.10.1",
          channel: "stable",
          latestVersion: latestVersionMock,
        }),
      });
    });
    await page.route("**/api/system/updates*", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          currentVersion: "0.10.1",
          latestVersion: latestVersionMock,
          updateAvailable: false,
          channel: "stable",
          checkedAt: Date.now(),
        }),
      });
    });
    await page.route("**/api/ops/nodes/updates/latest*", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          channel: "stable",
          release: {
            channel: "stable",
            latestVersion: latestVersionMock,
            tagName: `v${latestVersionMock}`,
            releaseUrl: `https://github.com/willtanoe/astermon/releases/tag/v${latestVersionMock}`,
            fetchedAtMs: Date.now(),
            assets: {
              x86_64: { filename: `astermon-node-${latestVersionMock}-linux-x86_64.tar.gz`, sha256: "deadbeef", sizeBytes: 1234 },
            },
          },
          error: null,
        }),
      });
    });
    await page.route("**/api/ops/nodes/*/self-update", async (route) => {
      singleUpdateCalls += 1;
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ approvalId: "apr_mock_up_1", actionHash: "hash_1", version: latestVersionMock }),
      });
    });
    await page.route("**/api/ops/nodes/updates/rollout", async (route) => {
      if (route.request().method() === "POST") {
        rolloutCalls += 1;
        await route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            rollout: {
              id: "roll_pw_1",
              targetVersion: latestVersionMock,
              status: "stopped",
              stopReason: "canary health check failed",
              createdAt: Date.now(),
              items: [
                { nodeId: "node_canary", label: "canary-01", isCanary: true, stage: "failed", reason: "canary health check failed" },
                { nodeId: "node_rest", label: "web-02", isCanary: false, stage: "skipped", reason: "stopped after canary failure" },
              ],
            },
          }),
        });
        return;
      }
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ rollout: null }) });
    });

    await openApp("fleet");
    await waitForNamedState(
      "fleet update available badge rendered",
      () => Boolean(document.querySelector(".ops-fleet-app .ops-update-link-badge")),
      { containerSelector: ".ops-fleet-app", timeoutMs: 5000 },
    );
    await page.locator(".ops-fleet-app .ops-update-link-badge").first().click();
    await waitForNamedState(
      "fleet node updates tab opened from fleet badge",
      () => (document.querySelector(".ops-fleet-updates-pane")?.innerText || "").includes("Astermon Hub (Read-only)"),
      { containerSelector: ".ops-fleet-updates-pane" },
    );

    const updatesText = await page.locator(".ops-fleet-updates-pane").innerText();
    assert.ok(updatesText.includes("Astermon Hub (Read-only)"), "Hub row must be read-only");
    assert.ok(updatesText.includes("Latest (stable):"), "Updates must display the active update channel");
    assert.ok(updatesText.includes("Unavailable"), "Ineligible nodes must show Unavailable");
    assert.ok(updatesText.includes("policy flag off"), "Policy-off node must show policy flag off");
    assert.ok(updatesText.includes("helper not installed"), "Helper-missing node must show helper not installed");
    assert.ok(updatesText.includes("helper status unknown (this agent version does not report it)"), "0.10.1 node must show unknown helper status");
    assert.ok(updatesText.includes("ready"), "Ready nodes must show ready");
    assert.ok(updatesText.includes("Update All Eligible (2)"), "Two ready nodes must be offered for rollout by default (unknown skipped)");

    // Clicking Request Update on unknown-readiness 0.10.1 node opens explicit confirmation dialog
    await page.locator('.ops-fleet-updates-pane tr:has-text("legacy-0101") button:has-text("Request Update")').click();
    await waitForNamedState(
      "unknown-readiness confirmation dialog shown",
      () => (document.body.innerText || "").includes("--enable-self-update-only"),
      { containerSelector: "body", timeoutMs: 5000 },
    );
    await page.locator('.modal button:has-text("Request Update"), .dialog button:has-text("Request Update")').last().click();
    await waitForNamedState(
      "single update request toast shown for legacy-0101",
      () => (document.body.innerText || "").includes("apr_mock_up_1"),
      { containerSelector: "body", timeoutMs: 5000 },
    );
    assert.equal(singleUpdateCalls, 1);

    await page.locator('.ops-fleet-updates-pane button:has-text("Update All Eligible (2)")').click();
    await waitForNamedState(
      "canary rollout failure displayed",
      () => (document.querySelector(".ops-fleet-updates-pane")?.innerText || "").includes("canary health check failed"),
      { containerSelector: ".ops-fleet-updates-pane", timeoutMs: 5000 },
    );
    assert.equal(rolloutCalls, 1);

    latestVersionMock = "0.11.0";
    await page.locator('.ops-fleet-updates-pane button:has-text("Check now")').first().click();
    await waitForNamedState(
      "compatibility gating disables node updates for 0.11.0",
      () => {
        const t = document.querySelector(".ops-fleet-updates-pane")?.innerText || "";
        return t.includes("Update All Eligible (0)") && t.includes("does not support node 0.11.0");
      },
      { containerSelector: ".ops-fleet-updates-pane", timeoutMs: 5000 },
    );
  });
}

if (import.meta.url === `file://${process.argv[1]}`) {
  runControlPanelUpdatesSuite().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
