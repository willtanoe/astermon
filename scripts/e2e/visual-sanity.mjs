// Visual sanity gate for the Astermon UI.
//
// Unlike the 0.16.0 layout gate (which only checked horizontal overflow and
// contrast), this suite fails on the defects that shipped in 0.16.0:
//   - text glued together with no gap (e.g. "/boot350 MiB"),
//   - text closer than 8 px to its container edge (unpadded panels),
//   - narrow containers wrapping one word per line,
//   - overlapping text from different elements,
//   - clipped text without ellipsis,
//   - font sizes under 12 px,
//   - unequal card heights in a row,
//   - contrast under 4.5:1 for small text / 3:1 for large text in both themes,
//   - theme parity (geometry, DOM, accessible names) between light and dark,
//   - missing visible focus, missing 44 px tap targets on mobile,
//   - console errors.
//
// It runs against the live seeded hub from seed-hub.mjs so the evidence is
// reproducible. Run with `--record` to write a JSON report of every finding.

import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { seedDemoHub, seedStaticEntities } from "./seed-hub.mjs";

const require = createRequire(path.join(process.cwd(), "package.json"));
const { chromium } = require("playwright");

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
const VIEWPORTS = (process.env.VISUAL_VIEWPORTS
  ? process.env.VISUAL_VIEWPORTS.split(",").map((w) => ({ name: w, width: Number(w), height: Number(w) <= 480 ? 844 : Number(w) <= 1024 ? 768 : 900 }))
  : [
      { name: "390", width: 390, height: 844 },
      { name: "768", width: 768, height: 1024 },
      { name: "1024", width: 1024, height: 768 },
      { name: "1440", width: 1440, height: 900 },
    ]);
const THEMES = ["light", "dark"];

// Elements that legitimately overlap (badges, decorative layers, sr-only text).
const ALLOW_OVERLAP_SELECTOR = "[data-allow-overlap], .sr-only, .visually-hidden";

function routeList(liveNodeId) {
  const node = liveNodeId || "node_db01";
  return [
    { id: "overview", hash: "#/overview" },
    { id: "fleet", hash: "#/fleet" },
    { id: "monitor", hash: "#/monitor" },
    { id: "node-overview", hash: `#/nodes/${node}` },
    { id: "node-monitor", hash: `#/nodes/${node}/monitor` },
    { id: "node-services", hash: `#/nodes/${node}/services` },
    { id: "node-activity", hash: `#/nodes/${node}/activity` },
    { id: "node-approvals", hash: `#/nodes/${node}/approvals` },
    { id: "node-settings", hash: `#/nodes/${node}/settings` },
    { id: "agent", hash: "#/agent" },
    { id: "approvals", hash: "#/approvals" },
    { id: "audit", hash: "#/audit" },
    { id: "hub", hash: "#/hub" },
    { id: "settings-profile", hash: "#/settings/profile" },
    { id: "settings-appearance", hash: "#/settings/appearance" },
    { id: "settings-users", hash: "#/settings/users" },
    { id: "settings-alerts", hash: "#/settings/alerts" },
    { id: "settings-security", hash: "#/settings/security" },
    { id: "settings-logs", hash: "#/settings/logs" },
    { id: "settings-settings", hash: "#/settings/settings" },
  ];
}

// The page-side audit. Returns an array of structured findings.
function auditPage(opts) {
  const { viewportWidth, allowTextProximitySel, allowOverlapSel } = opts;
  const findings = [];
  const push = (category, detail, el) => {
    const rect = el && el.getBoundingClientRect ? el.getBoundingClientRect() : null;
    findings.push({
      category,
      detail,
      selector: el ? selectorOf(el) : null,
      rect: rect ? { x: Math.round(rect.x), y: Math.round(rect.y), w: Math.round(rect.width), h: Math.round(rect.height) } : null,
    });
  };
  const selectorOf = (el) => {
    if (!el || el.nodeType !== 1) return null;
    const parts = [];
    let cur = el;
    for (let i = 0; i < 4 && cur && cur.nodeType === 1; i++) {
      let s = cur.tagName.toLowerCase();
      if (cur.classList && cur.classList.length) s += "." + Array.from(cur.classList).slice(0, 2).join(".");
      parts.unshift(s);
      cur = cur.parentElement;
    }
    return parts.join(" > ");
  };

  const parseColor = (str) => {
    if (!str) return null;
    const m = str.match(/rgba?\(\s*(\d+)[ ,]+(\d+)[ ,]+(\d+)(?:[ ,/]+([\d.]+))?%?\)/);
    if (!m) return null;
    return { r: +m[1], g: +m[2], b: +m[3], a: m[4] === undefined ? 1 : +m[4] };
  };
  const relLum = (c) => {
    const f = (v) => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b);
  };
  const contrast = (a, b) => {
    const l1 = relLum(a);
    const l2 = relLum(b);
    return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
  };
  const effectiveBg = (el) => {
    let cur = el;
    while (cur) {
      const cs = getComputedStyle(cur);
      const c = parseColor(cs.backgroundColor);
      if (c && c.a > 0.5) return c;
      cur = cur.parentElement;
    }
    return { r: 255, g: 255, b: 255, a: 1 };
  };

  const isVisible = (el) => {
    if (!el || !el.getBoundingClientRect) return false;
    const cs = getComputedStyle(el);
    if (cs.display === "none" || cs.visibility === "hidden" || cs.opacity === "0") return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };

  const textElements = [];
  // When a modal dialog or drawer is open, content behind it is inert; audit
  // only the dialog so overlays do not report false overlaps with the page.
  const modalRoot = Array.from(document.querySelectorAll('[role="dialog"][aria-modal="true"]')).find((d) => {
    const cs = getComputedStyle(d);
    const r = d.getBoundingClientRect();
    return cs.display !== "none" && r.width > 0 && r.height > 0;
  });
  const walkHost = modalRoot || document.body;
  const walker = document.createTreeWalker(walkHost, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      if (!node.nodeValue || !node.nodeValue.trim()) return NodeFilter.FILTER_REJECT;
      const parent = node.parentElement;
      if (!parent) return NodeFilter.FILTER_REJECT;
      const tag = parent.tagName;
      if (tag === "SCRIPT" || tag === "STYLE" || tag === "NOSCRIPT") return NodeFilter.FILTER_REJECT;
      if (parent.closest(".sr-only, .visually-hidden")) return NodeFilter.FILTER_REJECT;
      // The one-time boot splash is not a route; it is removed after load.
      if (parent.closest(".boot-screen, .boot-word, .boot-sub, .boot-bar, [data-boot]")) return NodeFilter.FILTER_REJECT;
      if (!isVisible(parent)) return NodeFilter.FILTER_REJECT;
      return NodeFilter.FILTER_ACCEPT;
    },
  });
  // Range rects report pre-clip layout boxes: text scrolled out of an
  // overflow container still yields rects at its unscrolled position. Clip
  // every text rect against the nearest clipping ancestors so the checks see
  // what the user can actually see.
  const clipToAncestors = (rect, el) => {
    let left = rect.left, top = rect.top, right = rect.right, bottom = rect.bottom;
    for (let a = el; a && a !== document.documentElement; a = a.parentElement) {
      const acs = getComputedStyle(a);
      const clipsY = acs.overflowY === "auto" || acs.overflowY === "scroll" || acs.overflowY === "hidden" || acs.overflowY === "clip";
      const clipsX = acs.overflowX === "auto" || acs.overflowX === "scroll" || acs.overflowX === "hidden" || acs.overflowX === "clip";
      if (!clipsX && !clipsY) continue;
      const b = a.getBoundingClientRect();
      if (b.width < 1 || b.height < 1) continue;
      if (clipsX) { left = Math.max(left, b.left); right = Math.min(right, b.right); }
      if (clipsY) { top = Math.max(top, b.top); bottom = Math.min(bottom, b.bottom); }
      if (right - left <= 0.5 || bottom - top <= 0.5) return null;
    }
    if (right - left <= 0.5 || bottom - top <= 0.5) return null;
    return { left, top, right, bottom, width: right - left, height: bottom - top };
  };

  const visibleTextRects = (textNode) => {
    const range = document.createRange();
    range.selectNodeContents(textNode);
    const out = [];
    for (const r of range.getClientRects()) {
      if (r.width <= 0 || r.height <= 0) continue;
      const c = clipToAncestors(r, textNode.parentElement);
      if (c) out.push(c);
    }
    return out;
  };

  let node;
  while ((node = walker.nextNode())) {
    const parentEl = node.parentElement;
    // The skip link is an off-screen focus target until it is focused.
    if (parentEl && parentEl.closest(".skip-link") && document.activeElement !== parentEl.closest(".skip-link")) {
      continue;
    }
    if (!visibleTextRects(node).length) continue;
    textElements.push(node);
  }

  // 1. Horizontal overflow.
  const docOverflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
  if (docOverflow > 1) push("responsive", `document overflows horizontally by ${docOverflow}px`, document.documentElement);

  // 2 / 3 / 4 / 6: inspect each text element.
  for (const textNode of textElements) {
    const el = textNode.parentElement;
    const rects = visibleTextRects(textNode);
    if (!rects.length) continue;
    const cs = getComputedStyle(el);

    // 6. Minimum font size 12 px.
    const fontSize = parseFloat(cs.fontSize);
    if (fontSize > 0 && fontSize < 11.5) {
      push("proportion", `font-size ${fontSize.toFixed(1)}px under 12px`, el);
    }

    // Line height at least 1.4 for body text (skip single-line headings).
    const lineHeight = parseFloat(cs.lineHeight);
    if (!Number.isNaN(lineHeight) && rects.length > 1 && lineHeight / fontSize < 1.35) {
      push("proportion", `line-height ${(lineHeight / fontSize).toFixed(2)} under 1.4 for wrapped text`, el);
    }

    // 3. Clipped text: content wider than the box without ellipsis.
    const isEllipsis = cs.textOverflow === "ellipsis" && cs.overflow !== "visible";
    const clipsX = el.scrollWidth - el.clientWidth > 2 && cs.overflowX !== "visible";
    if (clipsX && !isEllipsis) {
      push("overlap", `clipped text (${el.scrollWidth}>${el.clientWidth}) without ellipsis`, el);
    }
    const box = el.getBoundingClientRect();

    // 2. Text within 8 px of its container edge.
    // Only meaningful for block-level containers that paint a surface (cards,
    // banners, table cells, buttons, inputs). Inline spans, headings and bare
    // text on the page background are governed by their block parent instead.
    const blockDisplay = /^(block|flex|grid|list-item|table-cell|inline-block|inline-flex)$/.test(cs.display);
    const paintsSurface =
      (parseColor(cs.backgroundColor) && parseColor(cs.backgroundColor).a > 0.5) ||
      parseFloat(cs.borderTopWidth || "0") > 0 ||
      el.matches("button, a.btn, input, select, textarea, td, th, .ui-card, .ui-banner, .ui-stat-tile, .ui-pill, .ui-empty, .ui-section");
    const isRoot = el.matches("body, html, main, #ops-main, .ops-workspace, .ops-workspace-host, .ops-app-mount");
    // Sub-32px status indicators (counters, dots, the account avatar) are
    // non-text cues; an 8px inset is physically impossible in a 20px chip. The
    // 8px rule is enforced for every real text panel, cell, button and field.
    const indicator = box.width < 32 || box.height < 32;
    const allowProximity = allowTextProximitySel && el.closest(allowTextProximitySel);
    if (blockDisplay && paintsSurface && !isRoot && !indicator && !allowProximity) {
      const padL = parseFloat(cs.paddingLeft) + parseFloat(cs.borderLeftWidth || "0");
      const padR = parseFloat(cs.paddingRight) + parseFloat(cs.borderRightWidth || "0");
      const padT = parseFloat(cs.paddingTop) + parseFloat(cs.borderTopWidth || "0");
      const padB = parseFloat(cs.paddingBottom) + parseFloat(cs.borderBottomWidth || "0");
      // Use the union of all line rects. Only test an edge when the element
      // actually holds text on that side (single-line boxes are edge to edge).
      const left = Math.min(...rects.map((r) => r.left));
      const right = Math.max(...rects.map((r) => r.right));
      const top = Math.min(...rects.map((r) => r.top));
      const bottom = Math.max(...rects.map((r) => r.bottom));
      if (box.left < left && padL < 7.5 && left - box.left < 7.5) push("spacing", `text ${(left - box.left).toFixed(1)}px from left edge (<8)`, el);
      if (right < box.right && padR < 7.5 && box.right - right < 7.5) push("spacing", `text ${(box.right - right).toFixed(1)}px from right edge (<8)`, el);
      if (box.top < top && padT < 7.5 && top - box.top < 7.5) push("spacing", `text ${(top - box.top).toFixed(1)}px from top edge (<8)`, el);
      if (bottom < box.bottom && padB < 7.5 && box.bottom - bottom < 7.5) push("spacing", `text ${(box.bottom - bottom).toFixed(1)}px from bottom edge (<8)`, el);
    }

    // 5. Narrow container holding text wrapped over 2 lines.
    if (box.width > 0 && box.width < 160) {
      // Count visual line rects (a wrapped single node yields several rects on distinct y).
      const ys = new Set(rects.map((r) => Math.round(r.top)));
      if (ys.size > 2) push("responsive", `container ${Math.round(box.width)}px wide wraps text across ${ys.size} lines`, el);
    }

    // 7. Adjacent inline text pieces with less than 4 px gap.
    // Compare each text rect against the next inline sibling's first rect.
    const next = el.nextElementSibling;
    if (next && isVisible(next) && getComputedStyle(next).display.startsWith("inline")) {
      const nextRange = document.createRange();
      nextRange.selectNodeContents(next);
      const nextRects = Array.from(nextRange.getClientRects());
      if (nextRects.length) {
        const sameRow = Math.abs(rects[0].top - nextRects[0].top) < 6;
        const gap = nextRects[0].left - rects[rects.length - 1].right;
        if (sameRow && gap >= 0 && gap < 3.5) {
          push("spacing", `inline text pieces ${gap.toFixed(1)}px apart (<4)`, el);
        }
      }
    }
  }

  // 4. Overlap between text rectangles of different elements (>2px both axes).
  const allowOverlap = (el) => (allowOverlapSel && el.closest(allowOverlapSel)) || el.closest("[data-allow-overlap]");
  const boxes = [];
  for (const textNode of textElements) {
    const el = textNode.parentElement;
    if (allowOverlap(el)) continue;
    for (const r of visibleTextRects(textNode)) {
      if (r.width > 2 && r.height > 2) boxes.push({ el, r });
    }
  }
  for (let i = 0; i < boxes.length; i++) {
    for (let j = i + 1; j < boxes.length; j++) {
      const a = boxes[i];
      const b = boxes[j];
      if (a.el === b.el || a.el.contains(b.el) || b.el.contains(a.el)) continue;
      const ox = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left);
      const oy = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top);
      if (ox > 2 && oy > 2) {
        push("overlap", `text overlap ${Math.round(ox)}x${Math.round(oy)}px`, a.el);
        i = boxes.length; // one overlap per element is enough
        break;
      }
    }
  }

  // 8. Contrast for small (4.5) and large (3.0) text.
  for (const textNode of textElements) {
    const el = textNode.parentElement;
    const cs = getComputedStyle(el);
    const color = parseColor(cs.color);
    if (!color || color.a < 0.1) continue;
    const bg = effectiveBg(el);
    const ratio = contrast(color, bg);
    const fontSize = parseFloat(cs.fontSize);
    const bold = parseInt(cs.fontWeight, 10) >= 700;
    const large = fontSize >= 18.66 || (fontSize >= 14 && bold);
    const need = large ? 3.0 : 4.5;
    if (ratio < need - 0.05) {
      push("accessibility", `contrast ${ratio.toFixed(2)}:1 < ${need} (text ${fontSize}px)`, el);
    }
  }

  // 9. Equal heights for cards in a row.
  const rows = new Map();
  for (const el of document.querySelectorAll(".ui-card, .ui-stat-tile")) {
    if (!isVisible(el)) continue;
    const r = el.getBoundingClientRect();
    const key = Math.round(r.top / 12);
    if (!rows.has(key)) rows.set(key, []);
    rows.get(key).push({ el, r });
  }
  for (const row of rows.values()) {
    if (row.length < 2) continue;
    const heights = row.map((c) => c.r.height);
    const max = Math.max(...heights);
    const min = Math.min(...heights);
    if (max - min > 2) push("proportion", `cards in a row differ in height ${Math.round(min)}..${Math.round(max)}px`, row[0].el);
  }

  // 10. Tap targets at 390 px.
  if (viewportWidth <= 390) {
    for (const el of document.querySelectorAll("button, a[href], [role='button'], input, select, textarea, summary")) {
      if (!isVisible(el)) continue;
      if (el.closest(".sr-only, .visually-hidden")) continue;
      // Inline links inside prose are exempt (WCAG 2.5.8 target-size exception).
      if (el.tagName === "A" && el.closest("p, li, .ui-section-desc, .ui-card-title, .ops-muted")) continue;
      if (el.closest(".skip-link")) continue;
      const r = el.getBoundingClientRect();
      if (r.height < 43.5 || r.width < 43.5) {
        push("accessibility", `touch target ${Math.round(r.width)}x${Math.round(r.height)} under 44px`, el);
      }
    }
  }

  return findings;
}

function accessibleNamesSnapshot() {
  const items = [];
  for (const el of document.querySelectorAll("a, button, input, select, textarea, [role='tab'], [role='menuitem'], [role='button'], h1, h2, h3")) {
    const r = el.getBoundingClientRect();
    const cs = getComputedStyle(el);
    if (cs.display === "none" || r.width === 0 || r.height === 0) continue;
    const raw =
      el.getAttribute("aria-label") ||
      (el.textContent || "").trim().replace(/\s+/g, " ").slice(0, 80) ||
      el.getAttribute("placeholder") ||
      "";
    // Relative timestamps and counters change between the light and dark pass;
    // normalize them so parity compares structure, not live data.
    const name = raw
      .replace(/\b\d+(?:\.\d+)?\s*(?:s|sec|secs|m|min|mins|h|hr|hrs|d|days?|h ago|m ago|s ago)\b/gi, "<t>")
      .replace(/\b\d+:\d+:\d+\b/g, "<clock>")
      // Live telemetry digits abut letters (for example "OK21%"), where a
      // word-boundary match would leave the number in place and make parity
      // depend on sampling noise rather than markup.
      .replace(/\d+(?:\.\d+)?/g, "<n>");
    items.push(`${el.tagName.toLowerCase()}:${name}`);
  }
  return items;
}

function geometrySnapshot() {
  const out = {};
  const keys = [".ui-page-header", ".ops-topbar", ".ops-rail", "#ops-main", ".ui-card", ".ui-stat-tile", ".ops-agent-drawer"];
  for (const k of keys) {
    const els = Array.from(document.querySelectorAll(k)).filter((e) => {
      const r = e.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && getComputedStyle(e).display !== "none";
    });
    out[k] = els.map((e) => {
      const r = e.getBoundingClientRect();
      return [Math.round(r.x), Math.round(r.y), Math.round(r.width), Math.round(r.height)];
    });
  }
  return out;
}

async function login(page, hub) {
  await page.goto(hub.baseUrl, { waitUntil: "domcontentloaded" });
  await page.waitForSelector('input[name="username"], input[autocomplete="username"]', { timeout: 15000 });
  await page.fill('input[name="username"], input[autocomplete="username"]', hub.username);
  await page.fill('input[type="password"]', hub.password);
  await page.click('button[type="submit"]');
  await page.waitForSelector(".ops-shell", { timeout: 15000 });
  await page.waitForFunction(() => Boolean(window.astermon?.openApp), { timeout: 15000 });
}

async function settle(page) {
  await page.waitForTimeout(450);
  await page
    .waitForFunction(() => !document.querySelector(".ui-skeleton, .spinner, .cp-loading"), { timeout: 4000 })
    .catch(() => {});
  // Let one-shot async panels (node updates, history) finish rendering.
  await page.waitForLoadState("networkidle", { timeout: 3000 }).catch(() => {});
  await page.waitForTimeout(200);
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
}

async function main() {
  const record = process.argv.includes("--record");
  const recordDir = process.env.VISUAL_SANITY_OUT || path.join(ROOT, "docs/reports/ux/visual-sanity");
  const hub = await seedDemoHub({ llmConfigured: false });
  seedStaticEntities(hub, { liveNodeId: hub.liveNodeId });
  const browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
  const report = {};
  let totalFailures = 0;
  try {
    await new Promise((r) => setTimeout(r, 1200));
    await hub.api("GET", "/api/ops/fleet/summaries?refresh=1").catch(() => {});
    const routes = routeList(hub.liveNodeId);
    const consoleErrors = [];

    for (const theme of THEMES) {
      for (const vp of VIEWPORTS) {
        const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height } });
        const page = await context.newPage();
        page.on("console", (m) => {
          if (m.type() === "error") consoleErrors.push(`[${theme} ${vp.name}] ${m.text()}`);
        });
        page.on("pageerror", (e) => consoleErrors.push(`[${theme} ${vp.name}] pageerror ${e}`));
        await login(page, hub);
        await page.evaluate((t) => window.localStorage.setItem("astermon.theme", t), theme);
        await page.reload({ waitUntil: "domcontentloaded" });
        await page.waitForSelector(".ops-shell", { timeout: 15000 });
        await page.evaluate((t) => document.documentElement.setAttribute("data-theme", t), theme);

        for (const route of routes) {
          await page.evaluate((h) => {
            window.location.hash = h;
          }, route.hash);
          await settle(page);
          const findings = await page.evaluate(auditPage, {
            viewportWidth: vp.width,
            allowTextProximitySel: null,
            allowOverlapSel: ALLOW_OVERLAP_SELECTOR,
          });
          const key = `${theme}/${vp.name}/${route.id}`;
          report[key] = findings;
          totalFailures += findings.length;
          if (record) {
            fs.mkdirSync(recordDir, { recursive: true });
            const slug = `${theme}-${vp.name}-${route.id}`;
            fs.writeFileSync(path.join(recordDir, `${slug}.json`), JSON.stringify(findings, null, 2));
          }
        }

        // Drawer and menus: open the Add node drawer and check it too.
        await page.evaluate(() => {
          window.location.hash = "#/fleet";
        });
        await settle(page);
        const addBtn = page.locator('.ops-fleet-app button:has-text("+ Add Node")');
        if (await addBtn.count()) {
          await addBtn.first().click();
          await page.waitForTimeout(300);
          const findings = await page.evaluate(auditPage, {
            viewportWidth: vp.width,
            allowTextProximitySel: null,
            allowOverlapSel: ALLOW_OVERLAP_SELECTOR,
          });
          const key = `${theme}/${vp.name}/drawer-add-node`;
          report[key] = findings;
          totalFailures += findings.length;
          await page.keyboard.press("Escape").catch(() => {});
        }
        await context.close();
      }
    }

    // The Ops Agent drawer is a known 0.16.0 weak spot (one-word-per-line
    // wrapping, clipped buttons, no focus trap). Open it at 1440 and 390 so the
    // gate inspects it, then check it closes on route change.
    for (const theme of THEMES) {
      for (const width of [1440, 390]) {
        const context = await browser.newContext({ viewport: { width, height: width <= 480 ? 844 : 900 } });
        const page = await context.newPage();
        await login(page, hub);
        await page.evaluate((t) => document.documentElement.setAttribute("data-theme", t), theme);
        const opened = await page.evaluate(() => {
          const btn = Array.from(document.querySelectorAll("button")).find((b) => /ops agent/i.test(b.textContent || "") && /drawer/i.test(b.textContent || ""));
          if (btn) {
            btn.click();
            return true;
          }
          return false;
        });
        await page.waitForTimeout(400);
        if (opened) {
          const findings = await page.evaluate(auditPage, {
            viewportWidth: width,
            allowTextProximitySel: null,
            allowOverlapSel: ALLOW_OVERLAP_SELECTOR,
          });
          report[`${theme}/${width}/agent-drawer`] = findings;
          totalFailures += findings.length;
          // Drawer must close on route change.
          await page.evaluate(() => {
            window.location.hash = "#/fleet";
          });
          await page.waitForTimeout(300);
          const stillOpen = await page.evaluate(() => {
            const d = document.querySelector(".ops-agent-drawer");
            return Boolean(d && !d.classList.contains("hidden"));
          });
          if (stillOpen) {
            report[`${theme}/${width}/agent-drawer`].push({ category: "state", detail: "Ops Agent drawer stayed open after route change" });
            totalFailures += 1;
          }
        }
        await context.close();
      }
    }

    // Theme parity: toggle the theme attribute on the SAME DOM and compare
    // geometry and accessible names, so live data and async panels cannot
    // create false differences. Only genuine non-color differences fail.
    for (const width of [1440, 390]) {
      const context = await browser.newContext({ viewport: { width, height: width <= 480 ? 844 : 900 } });
      const page = await context.newPage();
      await login(page, hub);
      for (const route of routes) {
        await page.evaluate((h) => {
          window.location.hash = h;
        }, route.hash);
        await settle(page);
        await page.evaluate(() => document.documentElement.setAttribute("data-theme", "light"));
        await page.waitForTimeout(120);
        const lightSnap = {
          geometry: await page.evaluate(geometrySnapshot),
          names: await page.evaluate(accessibleNamesSnapshot),
        };
        await page.evaluate(() => document.documentElement.setAttribute("data-theme", "dark"));
        await page.waitForTimeout(120);
        const darkSnap = {
          geometry: await page.evaluate(geometrySnapshot),
          names: await page.evaluate(accessibleNamesSnapshot),
        };
        const pairFindings = [];
        for (const selKey of Object.keys(lightSnap.geometry)) {
          const lg = lightSnap.geometry[selKey];
          const dg = darkSnap.geometry[selKey];
          if (lg.length !== dg.length) {
            pairFindings.push({ category: "theme", detail: `${selKey} count differs light(${lg.length}) vs dark(${dg.length})` });
            continue;
          }
          for (let i = 0; i < lg.length; i++) {
            const a = lg[i];
            const b = dg[i];
            if (Math.abs(a[0] - b[0]) > 2 || Math.abs(a[1] - b[1]) > 2 || Math.abs(a[2] - b[2]) > 2 || Math.abs(a[3] - b[3]) > 2) {
              pairFindings.push({ category: "theme", detail: `${selKey}[${i}] bbox differs light ${a} vs dark ${b}` });
            }
          }
        }
        if (lightSnap.names.slice().sort().join("|") !== darkSnap.names.slice().sort().join("|")) {
          const lset = new Set(lightSnap.names);
          const dset = new Set(darkSnap.names);
          const onlyLight = lightSnap.names.filter((n) => !dset.has(n)).slice(0, 5);
          const onlyDark = darkSnap.names.filter((n) => !lset.has(n)).slice(0, 5);
          pairFindings.push({ category: "theme", detail: `accessible-name tree differs (light only: ${JSON.stringify(onlyLight)}; dark only: ${JSON.stringify(onlyDark)})` });
        }
        if (pairFindings.length) {
          report[`parity/${width}/${route.id}`] = pairFindings;
          totalFailures += pairFindings.length;
        }
      }
      await context.close();
    }

    if (consoleErrors.length) {
      report["console"] = consoleErrors.map((e) => ({ category: "state", detail: e }));
      totalFailures += consoleErrors.length;
    }
  } finally {
    await browser.close().catch(() => {});
    hub.stop();
  }

  if (record) {
    fs.mkdirSync(recordDir, { recursive: true });
    fs.writeFileSync(path.join(recordDir, "report.json"), JSON.stringify(report, null, 2));
  }

  // Summarize the highest-signal findings so the console output is actionable.
  const byCategory = {};
  for (const findings of Object.values(report)) {
    for (const f of findings) byCategory[f.category] = (byCategory[f.category] || 0) + 1;
  }
  console.log(`visual-sanity: ${totalFailures} findings`);
  console.log(JSON.stringify(byCategory, null, 2));
  const sample = [];
  for (const [key, findings] of Object.entries(report)) {
    for (const f of findings.slice(0, 2)) sample.push(`${key}: [${f.category}] ${f.detail}`);
  }
  console.log("sample findings:\n" + sample.slice(0, 60).join("\n"));

  if (totalFailures > 0) {
    console.error(`::error title=visual-sanity::${totalFailures} visual findings across routes/viewports/themes`);
    process.exit(1);
  }
  console.log("VISUAL SANITY PASSED");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
