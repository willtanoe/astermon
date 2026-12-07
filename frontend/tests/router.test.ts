import test from "node:test";
import assert from "node:assert/strict";
import { appIdToHash, parseHash } from "../src/core/router";

test("parseHash routes all canonical ops shell hash paths", () => {
  assert.deepEqual(parseHash("").canonicalHash, "#/overview");
  assert.deepEqual(parseHash("#/").canonicalHash, "#/overview");
  assert.deepEqual(parseHash("#/unknown/foo").canonicalHash, "#/overview");

  const fleet = parseHash("#/fleet?tab=updates");
  assert.equal(fleet.appId, "fleet");
  assert.equal(fleet.tab, "updates");
  assert.equal(fleet.canonicalHash, "#/fleet?tab=updates");

  const mon = parseHash("#/nodes/node_abc/monitor?tab=updates");
  assert.equal(mon.appId, "monitor");
  assert.equal(mon.nodeId, "node_abc");
  assert.equal(mon.tab, "updates");
  assert.equal(mon.canonicalHash, "#/nodes/node_abc/monitor?tab=updates");

  const hub = parseHash("#/hub");
  assert.equal(hub.appId, "hub");
  assert.equal(hub.canonicalHash, "#/hub");

  const agent = parseHash("#/agent?node=node_1");
  assert.equal(agent.appId, "agent");
  assert.equal(agent.nodeId, "node_1");

  const appr = parseHash("#/approvals?node=node_1");
  assert.equal(appr.appId, "approvals");
  assert.equal(appr.nodeId, "node_1");

  const audit = parseHash("#/audit?node=node_1");
  assert.equal(audit.appId, "audit");
  assert.equal(audit.nodeId, "node_1");

  const settings = parseHash("#/settings/security");
  assert.equal(settings.appId, "controlpanel");
  assert.equal(settings.section, "security");
  assert.equal(settings.canonicalHash, "#/settings/security");
});

test("appIdToHash maps app IDs and params to canonical hash routes", () => {
  assert.equal(appIdToHash("overview"), "#/overview");
  assert.equal(appIdToHash("fleet", { tab: "updates" }), "#/fleet?tab=updates");
  assert.equal(appIdToHash("monitor", { nodeId: "node_42" }), "#/nodes/node_42/monitor");
  assert.equal(appIdToHash("hub"), "#/hub");
  assert.equal(appIdToHash("agent", { nodeId: "node_42" }), "#/agent?node=node_42");
  assert.equal(appIdToHash("approvals", { nodeId: "node_42" }), "#/approvals?node=node_42");
  assert.equal(appIdToHash("audit", { nodeId: "node_42" }), "#/audit?node=node_42");
  assert.equal(appIdToHash("logs"), "#/settings/logs");
  assert.equal(appIdToHash("controlpanel", { section: "users" }), "#/settings/users");
});
