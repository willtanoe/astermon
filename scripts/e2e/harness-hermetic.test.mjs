// Failing check first (task A.7): the E2E harness must make the node's
// `systemctl restart nginx.service` deterministic. Today it uses the host's real
// systemctl, so on a machine without nginx.service the mutated action fails.
// This test asserts the hermetic setup exists in the harness source.
import fs from "node:fs";
import path from "node:path";
import assert from "node:assert/strict";

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
const src = fs.readFileSync(path.join(ROOT, "scripts/e2e/harness.mjs"), "utf8");

// 1. The harness must create a fake systemctl and put it on the node's PATH.
assert.match(src, /fakeSystemctl/, "harness must create a fake systemctl for the node");
assert.match(
  src,
  /PATH: `\$\{fakeBinDir\}/,
  "harness must put the fake systemctl on the node's PATH",
);

// 2. The node's spawn must actually receive that PATH (not just define it).
assert.match(
  src,
  /spawn\(NODE_BIN,[\s\S]*?env: \{[^}]*PATH/,
  "the node spawn must pass the fake-bin PATH in its env",
);

console.log("harness is hermetic for systemctl");
