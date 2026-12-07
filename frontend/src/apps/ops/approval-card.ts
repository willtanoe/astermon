// Shared approval card renderer used by both Ops Agent inline approvals and the Approvals window.

import { h } from "../../core/dom";
import { formatDateTime } from "../../core/format";
import {
  formatArgsSummary,
  formatCountdown,
  shortHash,
  type OpsApproval,
} from "./api";

export interface ApprovalCardOptions {
  nodeLabel?: string;
  currentVersion?: string;
  arch?: string;
  inline?: boolean;
  now?: number;
  onApprove: () => Promise<void>;
  onReject: () => Promise<void>;
}

export function createApprovalCard(
  item: OpsApproval,
  opts: ApprovalCardOptions,
): HTMLElement {
  const now = opts.now ?? Date.now();
  const nodeName = opts.nodeLabel ?? item.nodeLabel ?? item.nodeId;
  const countdown = item.status === "pending" ? formatCountdown(item.expiresAt, now) : item.status;

  let selfUpdateSummary: HTMLElement | null = null;
  if (item.tool === "node.self_update") {
    const argsObj =
      item.args && typeof item.args === "object" ? (item.args as Record<string, unknown>) : {};
    const targetVersion = typeof argsObj.version === "string" ? argsObj.version : "unknown";
    const sha256 = typeof argsObj.sha256 === "string" ? argsObj.sha256 : "unknown";
    const currentVersion = opts.currentVersion ?? item.nodeAgentVersion ?? "unknown";
    const arch = opts.arch ?? item.nodeArch ?? "x86_64";
    const cleanVer = targetVersion.replace(/^v/, "");
    const helperUnknown = item.nodeSelfUpdateHelperReady !== true;
    selfUpdateSummary = h(
      "div",
      { class: "ops-self-update-summary" },
      h(
        "div",
        { class: "ops-muted" },
        `Node: ${nodeName} | Current: ${currentVersion} -> Target: ${targetVersion} | Arch: ${arch} | SHA-256: ${sha256}`,
      ),
      ...(helperUnknown
        ? [
            h(
              "div",
              { class: "ops-banner ops-banner--warn" },
              `Helper status unknown (this agent version does not report it). If the helper is missing, this update fails safely and changes nothing. Install it with: sudo bash install-node.sh --enable-self-update-only --tarball astermon-node-${cleanVer}-linux-${arch}.tar.gz`,
            ),
          ]
        : []),
    );
  }

  const card = h(
    "article",
    { class: `ops-card${opts.inline ? " ops-inline-approval" : ""}` },
    h(
      "div",
      { class: "ops-card-head" },
      h("span", { class: "ops-node-badge ops-node-prominent" }, nodeName),
      h("strong", {}, item.tool),
      h("span", { class: `ops-pill ops-pill--risk-${item.riskLevel}` }, `${item.riskLevel} risk`),
      h("span", { class: `ops-pill ops-pill--${item.status}` }, item.status),
      item.runStatus
        ? h(
            "span",
            { class: `ops-pill ops-pill--${item.runStatus}` },
            item.runError ? `run: ${item.runError}` : `run: ${item.runStatus}`,
          )
        : null,
    ),
    h(
      "div",
      { class: "ops-card-meta" },
      h("span", { class: "ops-muted" }, `Hash: ${shortHash(item.actionHash)}`),
      item.requestedByUsername != null || item.requestedBy
        ? h("span", { class: "ops-muted" }, `Requested by: ${item.requestedByUsername ?? item.requestedBy}`)
        : null,
      h(
        "span",
        {
          class: "ops-muted",
          dataset: { expiresAt: item.status === "pending" ? String(item.expiresAt) : "0" },
        },
        item.status === "pending" ? `Expires in ${countdown}` : formatDateTime(item.createdAt),
      ),
    ),
    selfUpdateSummary,
    item.summary
      ? h(
          "div",
          { class: "ops-approval-details" },
          h("p", { class: "ops-approval-summary" }, `Summary: ${item.summary}`),
          item.effect ? h("p", { class: "ops-muted" }, `Effect: ${item.effect}`) : null,
          item.rollback ? h("p", { class: "ops-muted" }, `Rollback: ${item.rollback}`) : null,
          item.modelExplanation
            ? h(
                "p",
                { class: "ops-muted" },
                `Model explanation (unverified): ${item.modelExplanation}`,
              )
            : null,
        )
      : null,
    h("pre", { class: "ops-pre" }, formatArgsSummary(item.args)),
  );

  if (item.status === "pending" && item.expiresAt > now) {
    const approveBtn = h("button", { type: "button", class: "btn btn-primary btn-sm" }, "Approve");
    const rejectBtn = h("button", { type: "button", class: "btn btn-danger btn-sm" }, "Reject");

    approveBtn.addEventListener("click", () => {
      approveBtn.disabled = true;
      rejectBtn.disabled = true;
      void opts.onApprove().finally(() => {
        approveBtn.disabled = false;
        rejectBtn.disabled = false;
      });
    });

    rejectBtn.addEventListener("click", () => {
      approveBtn.disabled = true;
      rejectBtn.disabled = true;
      void opts.onReject().finally(() => {
        approveBtn.disabled = false;
        rejectBtn.disabled = false;
      });
    });

    card.append(h("div", { class: "ops-actions" }, approveBtn, rejectBtn));
  }

  return card;
}
