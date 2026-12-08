// Hash router for the Astermon responsive ops shell.
// Routes: #/overview, #/fleet, #/nodes/:id/monitor, #/monitor, #/hub,
// #/agent, #/approvals, #/audit, #/settings/:section.

export type RouteAppId =
  | "overview"
  | "fleet"
  | "monitor"
  | "hub"
  | "agent"
  | "approvals"
  | "audit"
  | "controlpanel";

export interface ParsedRoute {
  appId: RouteAppId;
  nodeId?: string;
  tab?: string;
  section?: string;
  query: Record<string, string>;
  canonicalHash: string;
}

export function parseHash(rawHash: string): ParsedRoute {
  const cleaned = rawHash.replace(/^#/, "").trim();
  const [rawPath = "", rawQuery = ""] = cleaned.split("?");
  const segments = rawPath.split("/").filter(Boolean);
  const sp = new URLSearchParams(rawQuery);
  const query: Record<string, string> = {};
  sp.forEach((v, k) => {
    query[k] = v;
  });

  if (segments.length === 0 || segments[0] === "overview") {
    return { appId: "overview", query, canonicalHash: "#/overview" };
  }

  if (segments[0] === "fleet") {
    const tab = query.tab;
    const qs = tab ? `?tab=${encodeURIComponent(tab)}` : "";
    return { appId: "fleet", ...(tab ? { tab } : {}), query, canonicalHash: `#/fleet${qs}` };
  }

  if (segments[0] === "nodes" && segments[1]) {
    const nodeId = decodeURIComponent(segments[1]);
    const rawTab = query.tab || segments[2] || "overview";
    const tab = rawTab === "overview" ? "overview" : rawTab;
    const canonicalHash =
      segments[2] === "monitor" && query.tab
        ? `#/nodes/${encodeURIComponent(nodeId)}/monitor?tab=${encodeURIComponent(query.tab)}`
        : tab === "overview"
          ? `#/nodes/${encodeURIComponent(nodeId)}`
          : `#/nodes/${encodeURIComponent(nodeId)}/${encodeURIComponent(tab)}`;
    return {
      appId: "monitor",
      nodeId,
      tab,
      query,
      canonicalHash,
    };
  }

  if (segments[0] === "monitor") {
    const tab = query.tab;
    const qs = tab ? `?tab=${encodeURIComponent(tab)}` : "";
    return { appId: "monitor", ...(tab ? { tab } : {}), query, canonicalHash: `#/monitor${qs}` };
  }

  if (segments[0] === "hub") {
    return { appId: "hub", query, canonicalHash: "#/hub" };
  }

  if (segments[0] === "agent") {
    const nodeId = query.node;
    const qs = nodeId ? `?node=${encodeURIComponent(nodeId)}` : "";
    return {
      appId: "agent",
      ...(nodeId ? { nodeId } : {}),
      query,
      canonicalHash: `#/agent${qs}`,
    };
  }

  if (segments[0] === "approvals") {
    const nodeId = query.node;
    const qs = nodeId ? `?node=${encodeURIComponent(nodeId)}` : "";
    return {
      appId: "approvals",
      ...(nodeId ? { nodeId } : {}),
      query,
      canonicalHash: `#/approvals${qs}`,
    };
  }

  if (segments[0] === "audit") {
    const nodeId = query.node;
    const qs = nodeId ? `?node=${encodeURIComponent(nodeId)}` : "";
    return {
      appId: "audit",
      ...(nodeId ? { nodeId } : {}),
      query,
      canonicalHash: `#/audit${qs}`,
    };
  }

  if (segments[0] === "settings") {
    const section = segments[1] || query.tab || "profile";
    return {
      appId: "controlpanel",
      section,
      tab: section,
      query,
      canonicalHash: `#/settings/${encodeURIComponent(section)}`,
    };
  }

  return { appId: "overview", query, canonicalHash: "#/overview" };
}

export function appIdToHash(appId: string, params?: Record<string, unknown>): string {
  const nodeId =
    typeof params?.nodeId === "string"
      ? params.nodeId
      : typeof params?.node === "string"
        ? params.node
        : undefined;
  const tab = typeof params?.tab === "string" ? params.tab : undefined;
  const section = typeof params?.section === "string" ? params.section : undefined;

  switch (appId) {
    case "overview":
      return "#/overview";
    case "fleet":
      return tab ? `#/fleet?tab=${encodeURIComponent(tab)}` : "#/fleet";
    case "monitor": {
      const qs = tab ? `?tab=${encodeURIComponent(tab)}` : "";
      return nodeId ? `#/nodes/${encodeURIComponent(nodeId)}/monitor${qs}` : `#/monitor${qs}`;
    }
    case "hub":
      return "#/hub";
    case "agent":
      return nodeId ? `#/agent?node=${encodeURIComponent(nodeId)}` : "#/agent";
    case "approvals":
      return nodeId ? `#/approvals?node=${encodeURIComponent(nodeId)}` : "#/approvals";
    case "audit":
      return nodeId ? `#/audit?node=${encodeURIComponent(nodeId)}` : "#/audit";
    case "logs":
      return "#/settings/logs";
    case "controlpanel":
      return `#/settings/${encodeURIComponent(section || tab || "profile")}`;
    default:
      return "#/overview";
  }
}
