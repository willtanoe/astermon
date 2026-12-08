import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  buildRadialGaugeModel,
  clampGaugePercent,
  evaluateGaugeStatus,
  gaugeArcGeometry,
  renderRadialGauge,
} from "../src/ui/radial-gauge.ts";
import type { AttentionThresholds } from "../src/apps/ops/api.ts";

const BACKEND_THRESHOLDS: AttentionThresholds = {
  diskWarnPct: 80,
  diskCritPct: 90,
  diskWarnMinFreeBytes: 2 * 1024 * 1024 * 1024,
  diskWarnMinTotalBytesForFreeFloor: 20 * 1024 * 1024 * 1024,
  inodeWarnPct: 85,
  inodeCritPct: 95,
  memWarnPct: 80,
  memCritPct: 92,
  swapUsedWarnPct: 50,
  swapThrashCritBps: 1024 * 1024,
  cpuWarnPct: 80,
  cpuCritPct: 95,
  loadPerCoreWarn: 1.0,
  loadPerCoreCrit: 2.0,
  staleSecs: 60,
  offlineSecs: 180,
};

describe("radial-gauge geometry and clamping", () => {
  it("clamps finite numbers to [0, 100] and returns null for non-finite inputs", () => {
    assert.equal(clampGaugePercent(0), 0);
    assert.equal(clampGaugePercent(50), 50);
    assert.equal(clampGaugePercent(100), 100);
    assert.equal(clampGaugePercent(-12.5), 0);
    assert.equal(clampGaugePercent(142), 100);
    assert.equal(clampGaugePercent(Number.NaN), null);
    assert.equal(clampGaugePercent(Number.POSITIVE_INFINITY), null);
    assert.equal(clampGaugePercent(null), null);
    assert.equal(clampGaugePercent(undefined), null);
  });

  it("computes consistent arc geometry for 0, 50, 100, out-of-range, and NaN", () => {
    const g0 = gaugeArcGeometry(0);
    const g50 = gaugeArcGeometry(50);
    const g100 = gaugeArcGeometry(100);
    const gNeg = gaugeArcGeometry(-10);
    const gOver = gaugeArcGeometry(120);
    const gNaN = gaugeArcGeometry(Number.NaN);

    assert.equal(g0.percent, 0);
    assert.equal(g0.dashOffset, g0.arcLength);
    assert.ok(Math.abs(g50.dashOffset - g50.arcLength * 0.5) < 1e-6);
    assert.equal(g100.percent, 100);
    assert.equal(g100.dashOffset, 0);
    assert.equal(gNeg.dashOffset, g0.dashOffset);
    assert.equal(gOver.dashOffset, g100.dashOffset);
    assert.equal(gNaN.dashOffset, g0.dashOffset);
  });
});

describe("radial-gauge status and thresholds", () => {
  it("maps values against backend AttentionThresholds", () => {
    assert.equal(
      evaluateGaugeStatus(79.9, BACKEND_THRESHOLDS.cpuWarnPct, BACKEND_THRESHOLDS.cpuCritPct, "online"),
      "ok",
    );
    assert.equal(
      evaluateGaugeStatus(80, BACKEND_THRESHOLDS.cpuWarnPct, BACKEND_THRESHOLDS.cpuCritPct, "online"),
      "warning",
    );
    assert.equal(
      evaluateGaugeStatus(95, BACKEND_THRESHOLDS.cpuWarnPct, BACKEND_THRESHOLDS.cpuCritPct, "online"),
      "critical",
    );
    assert.equal(
      evaluateGaugeStatus(91.9, BACKEND_THRESHOLDS.memWarnPct, BACKEND_THRESHOLDS.memCritPct, "online"),
      "warning",
    );
    assert.equal(
      evaluateGaugeStatus(92, BACKEND_THRESHOLDS.memWarnPct, BACKEND_THRESHOLDS.memCritPct, "online"),
      "critical",
    );
    assert.equal(
      evaluateGaugeStatus(90, BACKEND_THRESHOLDS.diskWarnPct, BACKEND_THRESHOLDS.diskCritPct, "online"),
      "critical",
    );
  });

  it("renders reason codes when metric is absent and node is online", () => {
    for (const reason of ["agent_too_old", "not_supported", "collect_failed", "pending"]) {
      const model = buildRadialGaugeModel({
        label: "CPU",
        value: null,
        nodeStatus: "online",
        reasonCode: reason,
        warnThreshold: BACKEND_THRESHOLDS.cpuWarnPct,
        critThreshold: BACKEND_THRESHOLDS.cpuCritPct,
      });
      assert.equal(model.status, "unknown");
      assert.equal(model.statusWord, "Unknown");
      assert.equal(model.centerValue, reason);
      assert.equal(model.ariaValueNow, null);
      assert.equal(model.ariaValueText, reason);
    }
  });

  it("handles stale and offline node states", () => {
    const stale = buildRadialGaugeModel({
      label: "Memory",
      value: 45,
      nodeStatus: "stale",
      dataAge: "Updated 2m ago",
      warnThreshold: BACKEND_THRESHOLDS.memWarnPct,
      critThreshold: BACKEND_THRESHOLDS.memCritPct,
    });
    assert.equal(stale.status, "stale");
    assert.equal(stale.statusWord, "Stale");
    assert.equal(stale.centerValue, "45");
    assert.equal(stale.ariaValueNow, "45");

    const offline = buildRadialGaugeModel({
      label: "Memory",
      value: 45,
      nodeStatus: "offline",
      dataAge: "Updated 10m ago",
    });
    assert.equal(offline.status, "offline");
    assert.equal(offline.statusWord, "Offline");
    assert.equal(offline.centerValue, "offline");
    assert.equal(offline.ariaValueNow, null);
    assert.equal(offline.ariaValueText, "offline");
  });
});

describe("radial-gauge DOM and ARIA attributes", () => {
  it("sets role=meter and required aria attributes", () => {
    type FakeEl = {
      tagName: string;
      className: string;
      textContent: string;
      innerHTML: string;
      attrs: Record<string, string>;
      children: FakeEl[];
      setAttribute(k: string, v: string): void;
      append(...nodes: FakeEl[]): void;
      appendChild(node: FakeEl): FakeEl;
    };
    const makeEl = (tag: string): FakeEl => ({
      tagName: tag,
      className: "",
      textContent: "",
      innerHTML: "",
      attrs: {},
      children: [],
      setAttribute(k: string, v: string) {
        this.attrs[k] = v;
      },
      append(...nodes: FakeEl[]) {
        this.children.push(...nodes);
      },
      appendChild(node: FakeEl) {
        this.children.push(node);
        return node;
      },
    });
    const prevDoc = (globalThis as { document?: unknown }).document;
    (globalThis as { document: { createElement: (t: string) => FakeEl } }).document = {
      createElement: makeEl,
    };
    try {
      const el = renderRadialGauge({
        label: "Disk",
        value: 84,
        unit: "%",
        subtitle: "/ (12 GiB free)",
        warnThreshold: BACKEND_THRESHOLDS.diskWarnPct,
        critThreshold: BACKEND_THRESHOLDS.diskCritPct,
        nodeStatus: "online",
      }) as unknown as FakeEl;

      assert.equal(el.attrs.role, "meter");
      assert.equal(el.attrs["aria-valuemin"], "0");
      assert.equal(el.attrs["aria-valuemax"], "100");
      assert.equal(el.attrs["aria-valuenow"], "84");
      assert.equal(el.attrs["aria-valuetext"], "84%");
      assert.equal(el.attrs["aria-label"], "Disk: 84% (Warning)");
      assert.ok(el.className.includes("mon-gauge--warning"));
    } finally {
      if (prevDoc === undefined) {
        delete (globalThis as { document?: unknown }).document;
      } else {
        (globalThis as { document?: unknown }).document = prevDoc;
      }
    }
  });
});
