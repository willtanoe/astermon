// Reusable, dependency-free SVG radial gauge component for Resource Monitor.

export type GaugeStatus = "ok" | "warning" | "critical" | "unknown" | "stale" | "offline";

export interface RadialGaugeOptions {
  label: string;
  value: number | null | undefined;
  unit?: string;
  subtitle?: string;
  warnThreshold?: number | null;
  critThreshold?: number | null;
  nodeStatus?: "online" | "stale" | "offline";
  reasonCode?: string | null;
  dataAge?: string | null;
  /** Optional custom status override (e.g., load 1m/core against 1.0x/2.0x). */
  statusOverride?: GaugeStatus;
  /** Optional center display override when value is known (e.g., "1.42x"). */
  displayValue?: string;
}

export interface GaugeGeometry {
  radius: number;
  circumference: number;
  arcLength: number;
  dashOffset: number;
  percent: number;
}

const CX = 60;
const CY = 56;
const RADIUS = 42;
const START_ANGLE_DEG = 150;
const SWEEP_ANGLE_DEG = 240;

export function clampGaugePercent(value: number | null | undefined): number | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  if (value <= 0) return 0;
  if (value >= 100) return 100;
  return value;
}

export function gaugeArcGeometry(percent: number | null | undefined, radius = RADIUS): GaugeGeometry {
  const clamped = clampGaugePercent(percent) ?? 0;
  const circumference = 2 * Math.PI * radius;
  const arcLength = circumference * (SWEEP_ANGLE_DEG / 360);
  const dashOffset = arcLength * (1 - clamped / 100);
  return {
    radius,
    circumference,
    arcLength,
    dashOffset,
    percent: clamped,
  };
}

export function tickPoint(
  percent: number,
  innerR: number,
  outerR: number,
): { x1: number; y1: number; x2: number; y2: number } {
  const clamped = clampGaugePercent(percent) ?? 0;
  const deg = START_ANGLE_DEG + (SWEEP_ANGLE_DEG * clamped) / 100;
  const rad = (deg * Math.PI) / 180;
  const cos = Math.cos(rad);
  const sin = Math.sin(rad);
  return {
    x1: Number((CX + innerR * cos).toFixed(2)),
    y1: Number((CY + innerR * sin).toFixed(2)),
    x2: Number((CX + outerR * cos).toFixed(2)),
    y2: Number((CY + outerR * sin).toFixed(2)),
  };
}

export function evaluateGaugeStatus(
  value: number | null | undefined,
  warnThreshold?: number | null,
  critThreshold?: number | null,
  nodeStatus?: "online" | "stale" | "offline",
): GaugeStatus {
  if (nodeStatus === "offline") return "offline";
  const clamped = clampGaugePercent(value);
  if (clamped === null) return "unknown";
  if (nodeStatus === "stale") return "stale";
  if (typeof critThreshold === "number" && Number.isFinite(critThreshold) && value! >= critThreshold) {
    return "critical";
  }
  if (typeof warnThreshold === "number" && Number.isFinite(warnThreshold) && value! >= warnThreshold) {
    return "warning";
  }
  return "ok";
}

export function statusWordFor(status: GaugeStatus): string {
  switch (status) {
    case "ok":
      return "OK";
    case "warning":
      return "Warning";
    case "critical":
      return "Critical";
    case "stale":
      return "Stale";
    case "offline":
      return "Offline";
    default:
      return "Unknown";
  }
}

export function escapeAttr(s: string): string {
  return s
    .replaceAll("&", "&amp;")
    .replaceAll('"', "&quot;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

export interface RadialGaugeModel {
  status: GaugeStatus;
  statusWord: string;
  centerValue: string;
  centerUnit: string;
  ariaLabel: string;
  ariaValueNow: string | null;
  ariaValueText: string;
  svgMarkup: string;
}

export function buildRadialGaugeModel(opts: RadialGaugeOptions): RadialGaugeModel {
  const clamped = clampGaugePercent(opts.value);
  const status =
    opts.statusOverride ??
    evaluateGaugeStatus(opts.value, opts.warnThreshold, opts.critThreshold, opts.nodeStatus);
  const statusWord = statusWordFor(status);

  let centerValue: string;
  let centerUnit = "";
  if (status === "offline") {
    centerValue = "offline";
  } else if (clamped === null) {
    centerValue = opts.reasonCode || "unknown";
  } else if (opts.displayValue) {
    centerValue = opts.displayValue;
    centerUnit = opts.unit ?? "";
  } else {
    centerValue = String(Math.round(clamped));
    centerUnit = opts.unit ?? "%";
  }

  const geom = gaugeArcGeometry(status === "offline" || clamped === null ? 0 : clamped);
  const showValueArc = status !== "offline" && clamped !== null && geom.percent > 0;

  const ticks: string[] = [];
  if (
    typeof opts.warnThreshold === "number" &&
    Number.isFinite(opts.warnThreshold) &&
    opts.warnThreshold > 0 &&
    opts.warnThreshold <= 100
  ) {
    const pt = tickPoint(opts.warnThreshold, RADIUS - 6, RADIUS + 6);
    ticks.push(
      `<line class="mon-gauge-tick mon-gauge-tick--warn" x1="${pt.x1}" y1="${pt.y1}" x2="${pt.x2}" y2="${pt.y2}" />`,
    );
  }
  if (
    typeof opts.critThreshold === "number" &&
    Number.isFinite(opts.critThreshold) &&
    opts.critThreshold > 0 &&
    opts.critThreshold <= 100
  ) {
    const pt = tickPoint(opts.critThreshold, RADIUS - 6, RADIUS + 6);
    ticks.push(
      `<line class="mon-gauge-tick mon-gauge-tick--crit" x1="${pt.x1}" y1="${pt.y1}" x2="${pt.x2}" y2="${pt.y2}" />`,
    );
  }

  const valueArc = showValueArc
    ? `<circle class="mon-gauge-arc" cx="${CX}" cy="${CY}" r="${RADIUS}" fill="none" stroke-width="8" stroke-linecap="round" stroke-dasharray="${geom.arcLength.toFixed(2)} ${geom.circumference.toFixed(2)}" stroke-dashoffset="${geom.dashOffset.toFixed(2)}" transform="rotate(${START_ANGLE_DEG} ${CX} ${CY})" />`
    : "";

  const svgMarkup = [
    `<svg class="mon-gauge-svg" viewBox="0 0 120 100" width="120" height="100" aria-hidden="true" focusable="false">`,
    `<circle class="mon-gauge-track" cx="${CX}" cy="${CY}" r="${RADIUS}" fill="none" stroke-width="8" stroke-linecap="round" stroke-dasharray="${geom.arcLength.toFixed(2)} ${geom.circumference.toFixed(2)}" transform="rotate(${START_ANGLE_DEG} ${CX} ${CY})" />`,
    valueArc,
    ...ticks,
    `</svg>`,
  ].join("");

  const ariaValueText =
    status === "offline"
      ? "offline"
      : clamped === null
        ? opts.reasonCode || "unknown"
        : `${centerValue}${centerUnit}`;
  const ariaValueNow = status === "offline" || clamped === null ? null : String(Math.round(clamped));
  const ariaLabel = `${opts.label}: ${ariaValueText} (${statusWord})`;

  return {
    status,
    statusWord,
    centerValue,
    centerUnit,
    ariaLabel,
    ariaValueNow,
    ariaValueText,
    svgMarkup,
  };
}

export function renderRadialGauge(
  opts: RadialGaugeOptions,
  historyEl?: Element | null,
): HTMLElement {
  const model = buildRadialGaugeModel(opts);
  const card = document.createElement("div");
  card.className = `mon-card mon-gauge-card mon-gauge--${model.status}`;
  card.setAttribute("role", "meter");
  card.setAttribute("aria-valuemin", "0");
  card.setAttribute("aria-valuemax", "100");
  if (model.ariaValueNow !== null) {
    card.setAttribute("aria-valuenow", model.ariaValueNow);
  }
  card.setAttribute("aria-valuetext", model.ariaValueText);
  card.setAttribute("aria-label", model.ariaLabel);

  const head = document.createElement("div");
  head.className = "mon-gauge-head";
  const labelEl = document.createElement("span");
  labelEl.className = "mon-card-title muted small";
  labelEl.textContent = opts.label;
  const statusEl = document.createElement("span");
  statusEl.className = `mon-gauge-status mon-gauge-status--${model.status}`;
  statusEl.textContent = model.statusWord;
  head.append(labelEl, statusEl);

  const dial = document.createElement("div");
  dial.className = "mon-gauge-dial";
  dial.innerHTML = model.svgMarkup;

  const center = document.createElement("div");
  center.className = "mon-gauge-center";
  const valEl = document.createElement("span");
  valEl.className =
    model.status === "unknown" || model.status === "offline"
      ? "mon-gauge-val is-reason"
      : "mon-gauge-val";
  valEl.textContent = model.centerValue;
  center.appendChild(valEl);
  if (model.centerUnit) {
    const unitEl = document.createElement("span");
    unitEl.className = "mon-gauge-unit muted small";
    unitEl.textContent = model.centerUnit;
    center.appendChild(unitEl);
  }
  dial.appendChild(center);

  card.append(head, dial);

  if (opts.subtitle) {
    const subEl = document.createElement("div");
    subEl.className = "mon-card-sub muted small";
    subEl.textContent = opts.subtitle;
    card.appendChild(subEl);
  }
  if (opts.dataAge && (model.status === "stale" || model.status === "offline")) {
    const ageEl = document.createElement("div");
    ageEl.className = "mon-gauge-age muted small";
    ageEl.textContent = opts.dataAge;
    card.appendChild(ageEl);
  }
  if (historyEl) {
    const sparkWrap = document.createElement("div");
    sparkWrap.className = "mon-gauge-spark";
    sparkWrap.appendChild(historyEl);
    card.appendChild(sparkWrap);
  }
  return card;
}
