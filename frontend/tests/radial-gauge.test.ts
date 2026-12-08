import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  buildRadialGaugeModel,
  clampGaugePercent,
  evaluateGaugeStatus,
  gaugeArcGeometry,
  renderRadialGauge,
} from "../src/ui/radial-gauge.ts";
import type { AttentionThresholds, NodeMetricStatuses } from "../src/apps/ops/api.ts";

interface ContractCase {
  name: string;
  metricStatuses: NodeMetricStatuses;
  diskAttentionCount: number;
}

interface AttentionContractFixture {
  thresholds: AttentionThresholds;
  cases: ContractCase[];
}

// Load the backend-generated contract fixture directly (never hand-copy thresholds).
const fixturePath = resolve(process.cwd(), "..", "schemas/fixtures/attention_contract.json");
const CONTRACT: AttentionContractFixture = JSON.parse(readFileSync(fixturePath, "utf8"));
const THRESHOLDS = CONTRACT.thresholds;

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

describe("radial-gauge backend contract parity", () => {
  it("maps values against backend AttentionThresholds loaded from schemas/fixtures/attention_contract.json", () => {
    assert.equal(
      evaluateGaugeStatus(THRESHOLDS.cpuWarnPct - 0.1, THRESHOLDS.cpuWarnPct, THRESHOLDS.cpuCritPct, "online"),
      "ok",
    );
    assert.equal(
      evaluateGaugeStatus(THRESHOLDS.cpuWarnPct, THRESHOLDS.cpuWarnPct, THRESHOLDS.cpuCritPct, "online"),
      "warning",
    );
    assert.equal(
      evaluateGaugeStatus(THRESHOLDS.cpuCritPct, THRESHOLDS.cpuWarnPct, THRESHOLDS.cpuCritPct, "online"),
      "critical",
    );
    assert.equal(
      evaluateGaugeStatus(THRESHOLDS.memWarnPct, THRESHOLDS.memWarnPct, THRESHOLDS.memCritPct, "online"),
      "warning",
    );
    assert.equal(
      evaluateGaugeStatus(THRESHOLDS.memCritPct, THRESHOLDS.memWarnPct, THRESHOLDS.memCritPct, "online"),
      "critical",
    );
    assert.equal(
      evaluateGaugeStatus(THRESHOLDS.diskCritPct, THRESHOLDS.diskWarnPct, THRESHOLDS.diskCritPct, "online"),
      "critical",
    );
  });

  it("consumes backend metricStatuses for /boot, small partitions (< 20 GiB), large partitions, stale, offline, and unknown", () => {
    const byName = new Map(CONTRACT.cases.map((c) => [c.name, c]));

    const boot = byName.get("boot_mount_low_free");
    assert.ok(boot);
    assert.equal(boot.diskAttentionCount, 0);
    assert.equal(boot.metricStatuses.disk.status, "ok");

    const small = byName.get("small_partition_under_20gib_low_free");
    assert.ok(small);
    assert.equal(small.diskAttentionCount, 0);
    assert.equal(small.metricStatuses.disk.status, "ok");

    const large = byName.get("large_partition_low_free");
    assert.ok(large);
    assert.equal(large.diskAttentionCount, 1);
    assert.equal(large.metricStatuses.disk.status, "warning");
    const largeGauge = buildRadialGaugeModel({
      label: "Disk",
      value: 75,
      warnThreshold: THRESHOLDS.diskWarnPct,
      critThreshold: THRESHOLDS.diskCritPct,
      statusOverride: large.metricStatuses.disk.status,
    });
    assert.equal(largeGauge.status, "warning");
    assert.equal(largeGauge.statusWord, "Warning");

    const unknown = byName.get("unknown_absent_metrics");
    assert.ok(unknown);
    for (const metric of ["cpu", "memory", "swap", "disk", "load"] as const) {
      const entry = unknown.metricStatuses[metric];
      assert.equal(entry.status, "unknown");
      const m = buildRadialGaugeModel({
        label: metric,
        value: null,
        statusOverride: entry.status,
        reasonCode: entry.reason ?? null,
      });
      assert.equal(m.status, "unknown");
      assert.equal(m.centerValue, entry.reason);
      assert.equal(m.ariaValueNow, null);
    }

    const stale = byName.get("stale_node");
    assert.ok(stale);
    const staleModel = buildRadialGaugeModel({
      label: "Memory",
      value: 40,
      statusOverride: stale.metricStatuses.memory.status,
      dataAge: "Updated 2m ago",
      warnThreshold: THRESHOLDS.memWarnPct,
      critThreshold: THRESHOLDS.memCritPct,
    });
    assert.equal(staleModel.status, "stale");
    assert.equal(staleModel.statusWord, "Stale");

    const offline = byName.get("offline_node");
    assert.ok(offline);
    const offlineModel = buildRadialGaugeModel({
      label: "Memory",
      value: 40,
      statusOverride: offline.metricStatuses.memory.status,
      dataAge: "Updated 10m ago",
    });
    assert.equal(offlineModel.status, "offline");
    assert.equal(offlineModel.statusWord, "Offline");
    assert.equal(offlineModel.centerValue, "offline");
    assert.equal(offlineModel.ariaValueNow, null);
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
        warnThreshold: THRESHOLDS.diskWarnPct,
        critThreshold: THRESHOLDS.diskCritPct,
        statusOverride: "warning",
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
