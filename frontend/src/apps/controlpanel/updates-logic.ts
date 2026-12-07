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
  if (node.allowSelfUpdate !== true) {
    return {
      eligible: false,
      reason: "Self-update disabled (set allow_self_update = true in /etc/astermon-node/policy.toml or reinstall with --enable-self-update).",
    };
  }
  return { eligible: true, reason: null };
}
