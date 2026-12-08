import fs from "node:fs";
import path from "node:path";

// Repo root, derived from this script's location so it works from any checkout.
const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const SRC = path.join(ROOT, "frontend/src");
const TOKENS = path.join(SRC, "styles/tokens.css");
const EXT = new Set([".css", ".ts"]);
const PATTERNS = [
  /#[0-9a-fA-F]{3,8}\b/g,
  /\brgba?\([^)]*\)/gi,
  /\bhsla?\([^)]*\)/gi,
  /:\s*(white|black|red|green|blue|orange|purple|gray|grey|yellow|pink|teal|navy|maroon|olive|lime|aqua|fuchsia|silver|gold|cyan|magenta)\b/gi,
];

function walk(dir, out = []) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const f = path.join(dir, e.name);
    if (e.isDirectory()) walk(f, out);
    else if (EXT.has(path.extname(e.name))) out.push(f);
  }
  return out;
}

// Is a selector a token-definition selector? True only for :root / html /
// body optionally carrying [data-theme] / [data-wallpaper*] attribute tests.
// Any class (.x), id (#x), pseudo-element (::x), type selector (div, span)
// or descendant combinator makes it a component rule.
function isTokenSelector(sel) {
  let s = sel.trim();
  if (!s) return false;
  // strip attribute tests
  s = s.replace(/\[[^\]]*\]/g, " ");
  // strip :root / html / body / * tokens and list separators
  const parts = s.split(/[\s,>+~]+/).filter((p) => p && p !== ":root" && p !== "html" && p !== "body" && p !== "*");
  return parts.length === 0;
}

function classify(file) {
  const text = fs.readFileSync(file, "utf8");
  const lines = text.split("\n");
  const result = { tokenDef: [], component: [], tokenLines: [] };

  let depth = 0;
  let selStart = 0; // char index where current selector began
  let inBlock = false;
  let blockToken = false;
  let lineOf = []; // char index -> line number

  // build char->line map
  {
    let ln = 1;
    for (let i = 0; i < text.length; i++) {
      lineOf[i] = ln;
      if (text[i] === "\n") ln++;
    }
  }

  let i = 0;
  while (i < text.length) {
    const ch = text[i];
    // strip comments
    if (ch === "/" && text[i + 1] === "*") {
      const end = text.indexOf("*/", i + 2);
      i = end === -1 ? text.length : end + 2;
      continue;
    }
    if (ch === "{") {
      if (depth === 0) {
        const sel = text.slice(selStart, i);
        blockToken = isTokenSelector(sel);
        inBlock = true;
      }
      depth++;
      i++;
      continue;
    }
    if (ch === "}") {
      depth--;
      if (depth === 0) {
        inBlock = false;
        blockToken = false;
        selStart = i + 1;
      }
      i++;
      continue;
    }
    if (ch === ";" && depth === 0) {
      // at-rules like @import; reset selector
      selStart = i + 1;
    }
    i++;
  }

  // now walk line by line for literals, using lineOf to recover block state
  // re-simulate with line granularity
  depth = 0;
  blockToken = false;
  selStart = 0;
  let lit = 0;
  for (let ln = 0; ln < lines.length; ln++) {
    const raw = lines[ln];
    const line = raw.replace(/\/\*.*?\*\//g, " ");
    // apply brace changes from this line to update blockToken BEFORE reading decls
    // we need blockToken as of the START of decls on this line; approximate by
    // processing braces left-to-right alongside literal detection.
    let out = "";
    let d = depth;
    let bt = blockToken;
    let startedThisLine = false;
    for (let c = 0; c < line.length; c++) {
      const cc = line[c];
      if (cc === "/" && line[c + 1] === "*") {
        const end = line.indexOf("*/", c + 2);
        if (end === -1) break;
        c = end + 1;
        out += " ";
        continue;
      }
      out += cc;
      if (cc === "{") {
        if (d === 0) {
          const sel = line.slice(0, c);
          bt = isTokenSelector(sel);
          startedThisLine = true;
        }
        d++;
      } else if (cc === "}") {
        d--;
        if (d === 0) {
          bt = false;
          startedThisLine = false;
        }
      }
    }
    depth = d;
    blockToken = bt;

    let count = 0;
    for (const re of PATTERNS) {
      const m = out.match(re);
      if (m) count += m.length;
    }
    if (count === 0) continue;
    const isDeclLine = /^\s*--[A-Za-z0-9-]+\s*:/.test(out);
    const isTokenDef = depth >= 1 && blockToken && isDeclLine;
    const bucket = isTokenDef ? result.tokenDef : result.component;
    for (let k = 0; k < count; k++) {
      bucket.push(ln + 1);
    }
    if (isTokenDef) result.tokenLines.push(ln + 1);
    lit += count;
  }
  return result;
}

const files = walk(SRC).filter((f) => path.resolve(f) !== TOKENS).sort();
let totalDef = 0;
let totalComp = 0;
const rows = [];
for (const file of files) {
  const r = classify(file);
  if (r.tokenDef.length === 0 && r.component.length === 0) continue;
  const rel = path.relative(ROOT, file).replaceAll("\\", "/");
  rows.push({ rel, def: r.tokenDef.length, comp: r.component.length, defLines: r.tokenLines });
  totalDef += r.tokenDef.length;
  totalComp += r.component.length;
}
rows.sort((a, b) => (b.def + b.comp) - (a.def + a.comp));
for (const r of rows) {
  let extra = "";
  if (r.def > 0 && r.defLines.length) {
    extra = `  tokenDefLines ${r.defLines[0]}-${r.defLines[r.defLines.length - 1]}`;
  }
  console.log(
    `${r.rel.padEnd(42)} tokenDef=${String(r.def).padStart(4)}  component=${String(r.comp).padStart(4)}${extra}`
  );
}
console.log(`\nTOTAL token-definitions (legitimate) = ${totalDef}`);
console.log(`TOTAL component literals (debt)      = ${totalComp}`);
console.log(`SUM                                   = ${totalDef + totalComp}`);
console.log(`RATCHET BASE (component count)        = ${totalComp}`);
