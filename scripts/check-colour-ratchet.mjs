#!/usr/bin/env node
// CI ratchet: fail when the count of colour-literal component usages outside
// tokens.css rises above the recorded baseline.
//
// This is NOT a full fix for colour-literal debt - it prevents the count from
// increasing. A later release must replace every remaining literal with a
// token, at which point the baseline should be reduced to 0 and this ratchet
// removed.
//
// The baseline counts only "component" literals: literals in CSS rules or
// TypeScript code. Palette definitions inside `:root`/`[data-theme]` blocks in
// theme.css and base.css are token sources, not debt, and are excluded by the
// classifier. Run scripts/classify-literals.mjs to reproduce the count.

import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const BASELINE = 524; // recorded 2026-12-09, classified at HEAD d936d30 + fixes

const script = path.join(ROOT, "scripts/classify-literals.mjs");
if (!fs.existsSync(script)) {
  console.error(`classify-literals.mjs not found at ${script}`);
  process.exit(1);
}

let stdout;
try {
  stdout = execFileSync("node", [script], { encoding: "utf8", cwd: ROOT });
} catch (e) {
  console.error("classify-literals.mjs failed:", e.stderr || e.message);
  process.exit(1);
}

const match = stdout.match(/RATCHET BASE \(component count\)\s+= (\d+)/);
if (!match) {
  console.error("Could not parse ratchet count from classify-literals.mjs output:\n" + stdout);
  process.exit(1);
}
const actual = parseInt(match[1], 10);
if (actual > BASELINE) {
  console.error(
    `colour-literal ratchet: component-literal count is ${actual}, ` +
      `exceeds baseline ${BASELINE}. ` +
      "Replace literals with design tokens in frontend/src/styles/tokens.css, " +
      "or lower the BASELINE in scripts/check-colour-ratchet.mjs if this " +
      "is a deliberate, reviewed change."
  );
  process.exit(1);
}
if (actual < BASELINE) {
  console.log(
    `colour-literal ratchet: ${actual} component literals (baseline ${BASELINE}). ` +
      `Consider lowering BASELINE in scripts/check-colour-ratchet.mjs to ${actual}.`
  );
} else {
  console.log(`colour-literal ratchet: ${actual} component literals (at baseline).`);
}
