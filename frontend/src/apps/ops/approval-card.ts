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
  const nodeName = opts.nodeLabel ?? item.nodeId;
  const countdown = item.status === "pending" ? formatCountdown(item.expiresAt, now) : item.status;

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
