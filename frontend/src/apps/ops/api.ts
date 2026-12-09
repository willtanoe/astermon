// Shared API client and formatting helpers for Ops Hub windows (agent, approvals, fleet, audit).

import type { ApiClient } from "../../core/api";

export interface OpsNode {
  id: string;
  label: string;
  status: string;
  online: boolean;
  agentVersion: string;
  supportedTools: string[];
  lastSeenAt: number | null;
  createdAt: number;
  revokedAt: number | null;
  isLocal?: boolean;
  localMutateEnabled?: boolean;
}

export interface CreatedEnrollmentToken {
  id: string;
  token: string;
  label: string;
  expiresAt: number;
  hubFingerprint?: string;
}

export interface OpsApproval {
  id: string;
  runId: string | null;
  nodeId: string;
  tool: string;
  toolVersion: number;
  args: Record<string, unknown>;
  actionHash: string;
  riskLevel: "low" | "high" | string;
  requestedBy: number;
  requestedByUsername: string | null;
  status: "pending" | "approved" | "denied" | "expired" | "consumed" | string;
  decidedBy: number | null;
  decisionReason: string | null;
  createdAt: number;
  expiresAt: number;
  decidedAt: number | null;
  consumedAt: number | null;
  nodeLabel?: string;
  nodeAgentVersion?: string;
  nodeArch?: string;
  nodeSelfUpdateHelperReady?: boolean | null;
  runStatus?: string | null;
  runError?: string | null;
  summary?: string | null;
  effect?: string | null;
  rollback?: string | null;
  modelExplanation?: string | null;
}

export interface OpsConversation {
  id: string;
  userId: number;
  title: string;
  scopeMode: "single" | "selected" | "all" | string;
  scopeNodeIds: string[];
  createdAt: number;
  updatedAt: number;
}

export interface OpsRun {
  id: string;
  userId: number;
  conversationId?: string | null;
  nodeId: string;
  scopeNodeIds?: string[];
  prompt: string;
  promptVersion: string;
  status: string;
  model: string;
  inputTokens: number;
  outputTokens: number;
  costUsd?: number;
  activeMs: number;
  pausedAt: number | null;
  finalSummary: string | null;
  error: string | null;
  createdAt: number;
  startedAt: number | null;
  finishedAt: number | null;
}

export interface ConversationRunBundle {
  run: OpsRun;
  steps: OpsStep[];
  approvals: OpsApproval[];
}

export interface OpsStep {
  id: number;
  runId: string;
  seq: number;
  stepType: string;
  tool: string | null;
  args: unknown;
  output: unknown;
  approvalId: string | null;
  status: string;
  createdAt: number;
}

export interface OpsAuditRecord {
  seq: number;
  ts: number;
  userId: number | null;
  runId: string | null;
  nodeId: string | null;
  tool: string | null;
  actionHash: string | null;
  approvalId: string | null;
  eventType: string;
  status: string;
  summary: string;
  prevHash: string;
  hash: string;
}

export interface AuditVerifyResult {
  valid: boolean;
  checkedRows: number;
  firstBrokenSeq: number | null;
  reason: string | null;
  latestHash: string | null;
}

export function isTerminalRunStatus(status: string): boolean {
  return status === "completed" || status === "failed" || status === "cancelled" || status === "timed_out";
}

export function shortHash(hash: string | null | undefined, len = 12): string {
  if (!hash) return "-";
  return hash.length > len ? `${hash.slice(0, len)}…` : hash;
}

export function formatCountdown(expiresAt: number, now = Date.now()): string {
  const diff = Math.max(0, Math.floor((expiresAt - now) / 1000));
  if (diff <= 0) return "Expired";
  const mins = Math.floor(diff / 60);
  const secs = diff % 60;
  return mins > 0 ? `${mins}m ${secs}s` : `${secs}s`;
}

export function formatArgsSummary(args: unknown): string {
  if (args == null) return "{}";
  try {
    return JSON.stringify(args, null, 2);
  } catch {
    return String(args);
  }
}

export async function listOpsNodes(api: ApiClient): Promise<OpsNode[]> {
  const res = await api.get<{ items: OpsNode[] }>("/api/ops/nodes");
  return res.items ?? [];
}

export async function createEnrollmentToken(api: ApiClient, label: string): Promise<CreatedEnrollmentToken> {
  return api.post<CreatedEnrollmentToken>("/api/ops/enrollment-tokens", { label });
}

export async function revokeOpsNode(api: ApiClient, nodeId: string): Promise<void> {
  await api.post(`/api/ops/nodes/${encodeURIComponent(nodeId)}/revoke`, {});
}

export interface LatestNodeUpdateResponse {
  channel: string;
  release: {
    channel: string;
    latestVersion: string;
    tagName: string;
    releaseUrl: string;
    fetchedAtMs: number;
    assets: Record<string, { filename: string; sha256: string; sizeBytes: number }>;
  } | null;
  error: string | null;
}

export async function getLatestNodeUpdate(
  api: ApiClient,
  refresh = false,
): Promise<LatestNodeUpdateResponse> {
  const q = refresh ? "?refresh=true" : "";
  return api.get<LatestNodeUpdateResponse>(`/api/ops/nodes/updates/latest${q}`);
}

export async function requestNodeSelfUpdate(
  api: ApiClient,
  nodeId: string,
  version?: string,
  arch?: string,
): Promise<{ status: string; approvalId: string; actionHash: string; version: string; sha256: string }> {
  return api.post(`/api/ops/nodes/${encodeURIComponent(nodeId)}/self-update`, {
    version,
    arch,
  });
}

export async function listApprovals(api: ApiClient, status?: string): Promise<OpsApproval[]> {
  const q = status ? `?status=${encodeURIComponent(status)}` : "";
  const res = await api.get<{ items: OpsApproval[] }>(`/api/ops/approvals${q}`);
  return res.items ?? [];
}

export async function decideApproval(
  api: ApiClient,
  approvalId: string,
  decision: "approve" | "deny",
  reason?: string,
  password?: string,
): Promise<{ status: string }> {
  return api.post(`/api/ops/approvals/${encodeURIComponent(approvalId)}/decision`, {
    decision,
    reason: reason || undefined,
    password: password || undefined,
  });
}

export async function listRuns(api: ApiClient): Promise<OpsRun[]> {
  const res = await api.get<{ items: OpsRun[] }>("/api/ops/runs");
  return res.items ?? [];
}

export async function getRunDetail(
  api: ApiClient,
  runId: string,
): Promise<{ run: OpsRun; steps: OpsStep[]; approvals?: OpsApproval[] }> {
  return api.get(`/api/ops/runs/${encodeURIComponent(runId)}`);
}

export async function startOpsRun(api: ApiClient, nodeId: string, prompt: string): Promise<OpsRun> {
  const res = await api.post<{ run: OpsRun }>("/api/ops/runs", { nodeId, prompt });
  return res.run;
}

export async function startScopedOpsRun(
  api: ApiClient,
  payload: {
    conversationId?: string;
    nodeId?: string;
    scopeMode: "single" | "selected" | "all";
    scopeNodeIds?: string[];
    prompt: string;
  },
): Promise<OpsRun> {
  const res = await api.post<{ run: OpsRun }>("/api/ops/runs", payload);
  return res.run;
}

export async function listConversations(api: ApiClient): Promise<OpsConversation[]> {
  const res = await api.get<{ items: OpsConversation[] }>("/api/ops/conversations");
  return res.items ?? [];
}

export async function createConversation(
  api: ApiClient,
  payload: { title?: string; scopeMode?: string; scopeNodeIds?: string[] },
): Promise<OpsConversation> {
  const res = await api.post<{ conversation: OpsConversation }>("/api/ops/conversations", payload);
  return res.conversation;
}

export async function getConversation(
  api: ApiClient,
  convId: string,
): Promise<{ conversation: OpsConversation; runs: ConversationRunBundle[] }> {
  return api.get(`/api/ops/conversations/${encodeURIComponent(convId)}`);
}

export async function updateConversation(
  api: ApiClient,
  convId: string,
  payload: { title?: string; scopeMode?: string; scopeNodeIds?: string[] },
): Promise<OpsConversation> {
  const res = await api.patch<{ conversation: OpsConversation }>(
    `/api/ops/conversations/${encodeURIComponent(convId)}`,
    payload,
  );
  return res.conversation;
}

export async function deleteConversation(api: ApiClient, convId: string): Promise<void> {
  await api.del(`/api/ops/conversations/${encodeURIComponent(convId)}`);
}

export async function cancelOpsRun(api: ApiClient, runId: string): Promise<OpsRun> {
  const res = await api.post<{ run: OpsRun }>(`/api/ops/runs/${encodeURIComponent(runId)}/cancel`, {});
  return res.run;
}

export async function listOpsAudit(
  api: ApiClient,
  filter: { nodeId?: string; tool?: string; eventType?: string; runId?: string },
): Promise<OpsAuditRecord[]> {
  const params = new URLSearchParams();
  if (filter.nodeId) params.set("nodeId", filter.nodeId);
  if (filter.tool) params.set("tool", filter.tool);
  if (filter.eventType) params.set("eventType", filter.eventType);
  if (filter.runId) params.set("runId", filter.runId);
  const qs = params.toString() ? `?${params.toString()}` : "";
  const res = await api.get<{ items: OpsAuditRecord[] }>(`/api/ops/audit${qs}`);
  return res.items ?? [];
}

export async function verifyAuditChain(api: ApiClient): Promise<AuditVerifyResult> {
  return api.get<AuditVerifyResult>("/api/ops/audit/verify");
}

export interface ScheduledAuditStatus {
  lastVerifiedAt: number;
  lastAnchorAt: number | null;
  anchorStale: boolean;
  result: AuditVerifyResult;
}

export async function getAuditStatus(api: ApiClient): Promise<ScheduledAuditStatus | null> {
  const res = await api.get<{ status: ScheduledAuditStatus | null }>("/api/ops/audit/status");
  return res.status ?? null;
}

export interface FleetSummaryRow {
  nodeId: string;
  label: string;
  online: boolean;
  lastSeenAt: number | null;
  cachedAt: number | null;
  load1: number | null;
  memUsedPercent: number | null;
  maxDiskPercent: number | null;
  servicesActive: number | null;
  servicesFailed: number | null;
}

export interface NodeServiceItem {
  name: string;
  load: string;
  active: string;
  sub: string;
  category?: string;
  fragmentPath?: string | null;
  description: string;
}

export interface NodeStatusReport {
  nodeId: string;
  label: string;
  online: boolean;
  agentVersion: string;
  lastSeenAt: number | null;
  cachedAt: number;
  overview: {
    hostname?: string;
    os?: string;
    kernel?: string;
    uptimeSecs?: number;
    load1?: number;
    load5?: number;
    load15?: number;
    cores?: number;
    memTotalKb?: number;
    memAvailableKb?: number;
    memUsedPercent?: number;
  } | null;
  disk: {
    maxUsedPercent?: number;
    filesystems?: Array<{ mount: string; usedPercent: number }>;
  } | null;
  services: {
    total?: number;
    active?: number;
    failed?: number;
    services?: NodeServiceItem[];
  } | null;
  processes: {
    processes?: Array<{
      pid: number;
      user: string;
      comm: string;
      cpuPercent: number;
      memPercent: number;
      rssKb: number;
    }>;
  } | null;
  ports: {
    ports?: Array<{ proto: string; state: string; localAddr: string; process: string }>;
  } | null;
  failedUnits: { failedCount?: number } | null;
  pm2: {
    available?: boolean;
    reason?: string;
    processes?: Array<{ name: string; pid: number; status: string; restarts: number; cpu: number; memoryBytes: number }>;
  } | null;
  unavailableTools: Record<string, string>;
}

export async function fetchFleetStatus(api: ApiClient, refresh = false): Promise<FleetSummaryRow[]> {
  const res = await api.get<{ nodes: FleetSummaryRow[] }>(`/api/ops/fleet/status${refresh ? "?refresh=1" : ""}`);
  return res.nodes ?? [];
}

export async function fetchNodeStatus(
  api: ApiClient,
  nodeId: string,
  refresh = false,
): Promise<NodeStatusReport> {
  const res = await api.get<{ status: NodeStatusReport }>(
    `/api/ops/nodes/${encodeURIComponent(nodeId)}/status${refresh ? "?refresh=1" : ""}`,
  );
  return res.status;
}

export interface UsageBudgets {
  perRunTokens: number;
  perDayTokens: number;
  perRunCostUsd: number;
  perDayCostUsd: number;
}

export interface UsageBucket {
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  costUsd: number;
  runs: number;
}

export interface OpsUsageReport {
  budgets: UsageBudgets;
  today: UsageBucket;
}

export async function fetchOpsUsage(api: ApiClient): Promise<OpsUsageReport> {
  const res = await api.get<{ usage: OpsUsageReport }>("/api/ops/usage");
  return res.usage;
}

export interface LocalNodeStatus {
  node: OpsNode | null;
  localMutateEnabled: boolean;
}

export async function getLocalNodeStatus(api: ApiClient): Promise<LocalNodeStatus> {
  return api.get<LocalNodeStatus>("/api/ops/local-node");
}

export async function setLocalNodeMutate(api: ApiClient, mutateEnabled: boolean): Promise<void> {
  await api.put("/api/ops/local-node/settings", { mutateEnabled });
}

export async function disableLocalNode(api: ApiClient): Promise<void> {
  await api.post("/api/ops/local-node/disable", {});
}

export interface MountSummary {
  mount: string;
  fsType?: string | null;
  usedBytes: number | null;
  totalBytes: number | null;
  freeBytes?: number | null;
  usedPercent: number | null;
  inodeUsedPercent?: number | null;
}

export interface NodeMetricSample {
  ts: number;
  cpuPercent: number | null;
  load1: number | null;
  memUsedPercent: number | null;
}

export interface FleetNodeSummary {
  nodeId: string;
  label: string;
  status: "online" | "offline" | "stale";
  online: boolean;
  isLocal: boolean;
  sinceAt: number | null;
  agentVersion: string | null;
  updateAvailable: boolean;
  latestVersion: string | null;
  allowSelfUpdate: boolean | null;
  selfUpdateHelperReady?: boolean | null;
  osShort: string | null;
  kernelShort: string | null;
  arch: string | null;
  cores: number | null;
  uptimeSecs: number | null;
  cpuPercent: number | null;
  load1: number | null;
  load5: number | null;
  load15: number | null;
  memUsedBytes: number | null;
  memTotalBytes: number | null;
  memUsedPercent: number | null;
  swapUsedBytes: number | null;
  swapTotalBytes: number | null;
  swapInBps?: number | null;
  swapOutBps?: number | null;
  mounts: MountSummary[] | null;
  maxDiskPercent: number | null;
  worstMount?: string | null;
  worstMountFreeBytes?: number | null;
  failedServiceCount: number | null;
  failedServiceNames: string[] | null;
  lastSeenAt: number | null;
  enrolledAt: number;
  hubFingerprint: string | null;
  cachedAt: number | null;
  mutateEnabled: boolean | null;
  allowedToolsCount: number | null;
  metricErrors?: Record<string, string> | null;
  metricStatuses?: NodeMetricStatuses | null;
  history: NodeMetricSample[];
}

export type MetricGaugeStatus =
  | "ok"
  | "warning"
  | "critical"
  | "unknown"
  | "stale"
  | "offline";

export interface MetricStatusEntry {
  status: MetricGaugeStatus;
  reason?: string | null;
}

export interface NodeMetricStatuses {
  cpu: MetricStatusEntry;
  memory: MetricStatusEntry;
  swap: MetricStatusEntry;
  disk: MetricStatusEntry;
  load: MetricStatusEntry;
}

export interface AttentionThresholds {
  diskWarnPct: number;
  diskCritPct: number;
  diskWarnMinFreeBytes: number;
  diskWarnMinTotalBytesForFreeFloor: number;
  inodeWarnPct: number;
  inodeCritPct: number;
  memWarnPct: number;
  memCritPct: number;
  swapUsedWarnPct: number;
  swapThrashCritBps: number;
  cpuWarnPct: number;
  cpuCritPct: number;
  loadPerCoreWarn: number;
  loadPerCoreCrit: number;
  staleSecs: number;
  offlineSecs: number;
}

export interface FleetSummariesResponse {
  items: FleetNodeSummary[];
  hubVersion: string;
  channel: string;
  latestVersion: string | null;
  thresholds?: AttentionThresholds;
}

export async function fetchFleetSummaries(
  api: ApiClient,
  refresh = false,
): Promise<FleetSummariesResponse> {
  const qs = refresh ? "?refresh=1" : "";
  return api.get<FleetSummariesResponse>(`/api/ops/fleet/summaries${qs}`);
}

export async function renameOpsNode(
  api: ApiClient,
  nodeId: string,
  label: string,
): Promise<{ ok: boolean; nodeId: string; label: string }> {
  return api.patch(`/api/ops/nodes/${encodeURIComponent(nodeId)}`, { label });
}

export interface PendingEnrollmentToken {
  id: string;
  label: string;
  expiresAt: number;
  createdAt: number;
}

export async function listPendingEnrollmentTokens(
  api: ApiClient,
): Promise<PendingEnrollmentToken[]> {
  const res = await api.get<{ tokens: PendingEnrollmentToken[] }>("/api/ops/enrollment-tokens");
  return res.tokens ?? [];
}

export async function revokePendingEnrollmentToken(
  api: ApiClient,
  tokenId: string,
): Promise<void> {
  await api.del(`/api/ops/enrollment-tokens/${encodeURIComponent(tokenId)}`);
}

export interface RolloutNodeItem {
  nodeId: string;
  label: string;
  approvalId: string;
  isCanary: boolean;
  stage: string;
  reason: string | null;
  updatedAt: number;
}

export interface RolloutState {
  id: string;
  targetVersion: string;
  status: "active" | "completed" | "stopped";
  stopReason: string | null;
  createdAt: number;
  items: RolloutNodeItem[];
}

export async function getUpdateRollout(api: ApiClient): Promise<RolloutState | null> {
  const res = await api.get<{ rollout: RolloutState | null }>("/api/ops/nodes/updates/rollout");
  return res.rollout ?? null;
}

export async function startUpdateRollout(
  api: ApiClient,
  nodeIds?: string[],
): Promise<RolloutState> {
  const res = await api.post<{ rollout: RolloutState }>("/api/ops/nodes/updates/rollout", {
    ...(nodeIds ? { nodeIds } : {}),
  });
  return res.rollout;
}
