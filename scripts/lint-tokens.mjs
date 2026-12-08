#!/usr/bin/env node
// Token lint (0.16.1 requirement): fail when a colour literal appears in any
// CSS or TypeScript file outside frontend/src/styles/tokens.css.
//
// Wired into pre-push-check.sh and .github/workflows/ci.yml once the legacy
// palette migration is complete. Run directly with:
//   node scripts/lint-tokens.mjs
// It exits 1 and lists every offending file and count until then.

import fs from "node:fs";
import path from "node:path";

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const SRC = path.join(ROOT, "frontend/src");
const TOKENS = path.join(SRC, "styles/tokens.css");
const EXT = new Set([".css", ".ts"]);

// Hex, rgb()/rgba(), hsl()/hsla(), and the named colours most likely to slip
// into component code. Named colours are matched case-insensitively as whole
// words so identifiers like `warningBorder` are not flagged.
const PATTERNS = [
  /#[0-9a-fA-F]{3,8}\b/g,
  /\brgba?\([^)]*\)/gi,
  /\bhsla?\([^)]*\)/gi,
  /:\s*(white|black|red|green|blue|orange|purple|gray|grey|yellow|pink|teal|navy|maroon|olive|lime|aqua|fuchsia|silver|gold|cyan|magenta)\b/gi,
];

function walk(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else if (EXT.has(path.extname(entry.name))) out.push(full);
  }
  return out;
}

const offenders = [];
for (const file of walk(SRC)) {
  if (path.resolve(file) === TOKENS) continue;
  const text = fs.readFileSync(file, "utf8");
  let count = 0;
  for (const re of PATTERNS) {
    const matches = text.match(re);
    if (matches) count += matches.length;
  }
  if (count > 0) offenders.push({ file: path.relative(ROOT, file), count });
}

if (offenders.length > 0) {
  offenders.sort((a, b) => b.count - a.count);
  console.error(`Token lint: ${offenders.length} file(s) contain colour literals outside tokens.css:`);
  for (const o of offenders) console.error(`  ${o.count.toString().padStart(4)}  ${o.file}`);
  process.exit(1);
}
console.log("Token lint: no colour literals outside frontend/src/styles/tokens.css");
