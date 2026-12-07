// Pure compatibility and eligibility helpers for Control Panel > Updates.

import type { FleetNodeSummary } from "../ops/api";
import { isNodeUpdateAvailable } from "../../core/scope";

function parseMajorMinor(v: string): [number, number] | null {
  const m = /^v?(\d+)\.(\d+)\./.exec(v.trim());
  if (!m) return null;
  return [Number(m[1]), Number(m[2])];
}

export function isVersionCompatibleWithHub(
  hubVersion: string,
  targetVersion: string,
): { ok: true } | { ok: false; reason: string } {
  const hub = parseMajorMinor(hubVersion);
  const tgt = parseMajorMinor(targetVersion);
  if (!hub || !tgt) {
    return { ok: true };
  }
  if (tgt[0] > hub[0] || (tgt[0] === hub[0] && tgt[1] > hub[1])) {
    return {
      ok: false,
      reason: `Hub ${hubVersion} does not support node ${targetVersion}: upgrade the hub to >= ${tgt[0]}.${tgt[1]}.0 first.`,
    };
  }
  return { ok: true };
}

export interface SelfUpdateReadiness {
  state: "unknown" | "policy_off" | "helper_missing" | "ready";
  label: string;
  reason: string | null;
}

export function selfUpdateReadiness(node: FleetNodeSummary): SelfUpdateReadiness {
  if (node.allowSelfUpdate === null) {
    return {
      state: "unknown",
      label: "not reported",
      reason: "Agent version does not report self-update capability.",
    };
  }
  if (node.allowSelfUpdate !== true) {
    return {
      state: "policy_off",
      label: "policy flag off",
      reason:
        "Policy flag off: run install-node.sh --enable-self-update-only on the node (or set allow_self_update = true and install the update helper units).",
    };
  }
  if (node.selfUpdateHelperReady === false) {
    return {
      state: "helper_missing",
      label: "helper not installed",
      reason:
        "Helper not installed or astermon-node-update.path is inactive: run install-node.sh --enable-self-update-only on this node.",
    };
  }
  if (node.selfUpdateHelperReady !== true) {
    return {
      state: "helper_missing",
      label: "helper not verified",
      reason:
        "Helper readiness not reported by this agent version; verify update units or upgrade the node agent.",
    };
  }
  return { state: "ready", label: "ready", reason: null };
}

export interface UpdateEligibility {
  eligible: boolean;
  reason: string | null;
}

export function evaluateNodeUpdateEligibility(
  node: FleetNodeSummary,
  hubVersion: string,
  latestVersion: string | null,
): UpdateEligibility {
  if (!latestVersion) {
    return { eligible: false, reason: "No cached release available." };
  }
  const compat = isVersionCompatibleWithHub(hubVersion, latestVersion);
  if (!compat.ok) {
    return { eligible: false, reason: compat.reason };
  }
  if (node.status !== "online") {
    return { eligible: false, reason: `Node is ${node.status}.` };
  }
  if (!isNodeUpdateAvailable(node, latestVersion)) {
    return { eligible: false, reason: "Already at latest version." };
  }
  const readiness = selfUpdateReadiness(node);
  if (readiness.state !== "ready") {
    return { eligible: false, reason: readiness.reason };
  }
  return { eligible: true, reason: null };
}
