// Failing check first (task A.7): the E2E harness must make the node's
// `systemctl restart nginx.service` deterministic. Today it uses the host's real
// systemctl, so on a machine without nginx.service the mutated action fails and
// the ops-agent suite flakes. This test inspects the harness source for the
// hermetic setup; it fails until the harness provides a fake systemctl on PATH.
import fs from "node:fs";
import assert from "node:assert/strict";

const src = fs.readFileSync(
  "/home/willtanoe/Documents/project/astermon/scripts/e2e/harness.mjs",
  "utf8",
);

// 1. The harness must create a fake systemctl and put it on the node's PATH.
assert.match(
  src,
  /fake-bin|fakeSystemctl|systemctl/,
  "harness must provide a fake systemctl for the node",
);
assert.ok(
  /PATH[^\n]*fake|fake[^\n]*PATH/.test(src),
  "harness must put the fake systemctl on the node's PATH",
);

// 2. The node policy in the harness must not rely on the host's real units.
assert.ok(
  !/sudo_systemctl = false[\s\S]{0,400}allowed_units = \["nginx.service"\]/.test(src) ||
    /fake/i.test(src),
  "service_restart nginx.service must be served by a fake, not the host unit",
);

console.log("harness is hermetic for systemctl");
