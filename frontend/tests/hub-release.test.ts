import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { describeHubReleaseState } from "../src/apps/hub/index.ts";

describe("Hub release status presentation", () => {
  it("renders up_to_date state with last successful check", () => {
    const res = describeHubReleaseState({
      currentVersion: "0.15.1",
      commit: "abcdef123456",
      status: "up_to_date",
      updateAvailable: false,
      latest: { version: "0.15.1", tag: "v0.15.1" },
      lastSuccessfulCheckAt: Date.now() - 120_000,
    });
    assert.equal(res.status, "up_to_date");
    assert.equal(res.pillText, "Up to date (v0.15.1)");
    assert.equal(res.errorText, null);
    assert.ok(res.summaryText.includes("Last successful check:"));
  });

  it("renders update_available state with target version", () => {
    const res = describeHubReleaseState({
      currentVersion: "0.15.0",
      status: "update_available",
      updateAvailable: true,
      latest: { version: "0.15.1", tag: "v0.15.1" },
      lastSuccessfulCheckAt: Date.now() - 60_000,
    });
    assert.equal(res.status, "update_available");
    assert.equal(res.pillText, "Update available: v0.15.1");
    assert.equal(res.errorText, null);
  });

  it("renders check_failed state on HTTP 403 with plain reason and last check time", () => {
    const res = describeHubReleaseState({
      currentVersion: "0.15.1",
      status: "check_failed",
      updateAvailable: false,
      latest: { version: "0.15.1" },
      checkError: "release server rate-limited the check (HTTP 403)",
      lastSuccessfulCheckAt: Date.now() - 3600_000,
    });
    assert.equal(res.status, "check_failed");
    assert.equal(res.pillText, "Check failed");
    assert.ok(res.errorText?.includes("HTTP 403"));
    assert.ok(res.errorText?.includes("Last successful check:"));
    assert.ok(!res.errorText?.toLowerCase().includes("unknown error"));
  });

  it("renders never_checked state honestly without claiming up to date", () => {
    const res = describeHubReleaseState({
      currentVersion: "0.15.1",
      status: "never_checked",
      updateAvailable: false,
      latest: null,
      lastSuccessfulCheckAt: null,
    });
    assert.equal(res.status, "never_checked");
    assert.equal(res.pillText, "Not checked yet");
    assert.ok(res.summaryText.includes("not been checked yet"));
    assert.equal(res.errorText, null);
  });
});
