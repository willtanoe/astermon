// Reusable demo/test seed for the Astermon hub used by the UI audit, the
// visual-sanity gate and the screenshot capture.
//
// It starts an isolated hub plus one real astermon-node (so at least one node
// reports live telemetry), then injects additional enrolled nodes in the
// database to cover every status the UI must render: online, stale, offline and
// an old agent version. It also seeds approvals, audit rows and both LLM
// states (configured / not configured) in a deterministic way.

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { makeSystemctlShim, nodeEnvWithShim } from "./hermetic.mjs";

const ROOT = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
export const HUB_BIN =
  process.env.ASTERMON_BIN ||
  (fs.existsSync(path.join(ROOT, "target/debug/astermon-hub"))
    ? path.join(ROOT, "target/debug/astermon-hub")
    : path.join(ROOT, "target/release/astermon-hub"));
export const NODE_BIN =
  process.env.ASTERMON_NODE_BIN ||
  (fs.existsSync(path.join(ROOT, "target/debug/astermon-node"))
    ? path.join(ROOT, "target/debug/astermon-node")
    : path.join(ROOT, "target/release/astermon-node"));

export function freePort() {
  return new Promise((resolve, reject) => {
    const s = net.createServer();
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
    s.on("error", reject);
  });
}

export async function waitForHealth(baseUrl, timeoutMs = 20000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`${baseUrl}/healthz`);
      if (r.ok) return;
    } catch {
      // retry until healthy
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Hub did not become healthy at ${baseUrl} within ${timeoutMs}ms`);
}

export const GENESIS_HASH = "GENESIS";

// RFC 8785 (JCS) canonical JSON: keys sorted, no whitespace. All seeded values
// are plain ASCII so JSON.stringify with sorted keys matches the Rust encoder.
export function auditHash(entry) {
  const ordered = {
    action_hash: entry.action_hash ?? null,
    approval_id: entry.approval_id ?? null,
    event_type: entry.event_type,
    node_id: entry.node_id ?? null,
    prev_hash: entry.prev_hash,
    run_id: entry.run_id ?? null,
    status: entry.status,
    summary: entry.summary,
    tool: entry.tool ?? null,
    ts: entry.ts,
    user_id: entry.user_id ?? null,
  };
  const jcs = JSON.stringify(ordered);
  return crypto.createHash("sha256").update(jcs, "utf8").digest("hex");
}

export async function seedDemoHub(opts = {}) {
  const { llmConfigured = false, withNode = true, tmpRoot } = opts;
  assert.ok(fs.existsSync(HUB_BIN), `missing hub binary: ${HUB_BIN}`);
  const tmp = tmpRoot || fs.mkdtempSync(path.join(os.tmpdir(), "astermon-seed-"));
  const dataDir = path.join(tmp, "hub-data");
  const nodeStateDir = path.join(tmp, "node-state");
  fs.mkdirSync(dataDir, { recursive: true });
  fs.mkdirSync(nodeStateDir, { recursive: true });

  const hubPort = await freePort();
  const baseUrl = `http://127.0.0.1:${hubPort}`;
  const hubEnv = {
    ...process.env,
    ASTERMON_BIND: `127.0.0.1:${hubPort}`,
    ASTERMON_DATA_DIR: dataDir,
    ASTERMON_SETUP_TOKEN_REQUIRED: "false",
    ...(llmConfigured
      ? {
          ASTERMON_LLM_BASE_URL: "http://127.0.0.1:9/v1",
          ASTERMON_LLM_API_KEY: "sk-seed-not-real",
          ASTERMON_LLM_MODEL: "deepseek-chat",
        }
      : {}),
  };
  const hubProc = spawn(HUB_BIN, ["serve"], { env: hubEnv, stdio: ["ignore", "pipe", "pipe"] });
  let hubLog = "";
  hubProc.stdout.on("data", (d) => (hubLog += d.toString()));
  hubProc.stderr.on("data", (d) => (hubLog += d.toString()));

  let nodeProc = null;
  const cleanup = () => {
    try {
      nodeProc?.kill("SIGTERM");
    } catch {
      /* ignore */
    }
    try {
      hubProc.kill("SIGTERM");
    } catch {
      /* ignore */
    }
    // The enrollment token file is a bearer credential; unlink it even when the
    // caller owns tmpRoot and we do not remove the whole directory.
    try {
      fs.rmSync(path.join(tmp, "enr.tok"), { force: true });
    } catch {
      /* ignore */
    }
    if (!tmpRoot) fs.rmSync(tmp, { recursive: true, force: true });
  };

  try {
    await waitForHealth(baseUrl);
    const setupRes = await fetch(`${baseUrl}/api/setup`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: baseUrl },
      body: JSON.stringify({ username: "admin", password: "Admin-Password-123!" }),
    });
    assert.equal(setupRes.status, 201, `setup failed: ${setupRes.status}`);

    const loginRes = await fetch(`${baseUrl}/api/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: baseUrl },
      body: JSON.stringify({ username: "admin", password: "Admin-Password-123!" }),
    });
    assert.equal(loginRes.status, 200, `login failed: ${loginRes.status}`);
    const loginJson = await loginRes.json();
    const cookie = loginRes.headers.get("set-cookie")?.split(";")[0] ?? "";
    const csrf = loginJson.csrfToken;

    const api = async (method, endpoint, body) => {
      const res = await fetch(`${baseUrl}${endpoint}`, {
        method,
        headers: {
          "Content-Type": "application/json",
          Origin: baseUrl,
          Cookie: cookie,
          "X-CSRF-Token": csrf,
        },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      const text = await res.text();
      let json = null;
      try {
        json = text ? JSON.parse(text) : null;
      } catch {
        json = text;
      }
      if (!res.ok) throw new Error(`seed ${method} ${endpoint} -> ${res.status}: ${text.slice(0, 300)}`);
      return json;
    };

    // Real node for live telemetry.
    let liveNodeId = null;
    if (withNode) {
      const tok = await api("POST", "/api/ops/enrollment-tokens", { label: "web-01" });
      const token = tok.token?.token ?? tok.token;
      const tokFile = path.join(tmp, "enr.tok");
      fs.writeFileSync(tokFile, token, { mode: 0o600 });
      execFileSync(NODE_BIN, [
        "enroll",
        "--hub-url",
        baseUrl,
        "--token-file",
        tokFile,
        "--state-dir",
        nodeStateDir,
      ]);
      // The node CLI defaults --policy to /etc/astermon-node/policy.toml, a
      // path only the system installer creates. A test node must get its own
      // fail-closed policy in its state dir and pass --policy explicitly, the
      // way install.sh launches the real service. Without this the node exits
      // before connecting ("policy load failed") and never comes online.
      const nodePolicyPath = path.join(nodeStateDir, "policy.toml");
      fs.writeFileSync(
        nodePolicyPath,
        [
          "# Fail-closed local policy for the seeded test node.",
          "allowed_tools = [",
          '  "node_overview",',
          '  "service_status",',
          '  "services_list",',
          '  "failed_units",',
          '  "journal_read",',
          '  "disk_usage",',
          '  "top_processes",',
          '  "listening_ports",',
          '  "firewall_summary",',
          '  "fail2ban_status",',
          '  "config_read",',
          '  "pm2_status",',
          "]",
          "allowed_units = []",
          "status_services = []",
          "# config_read is intentionally NOT enabled on the seeded node: the",
          "# hub-side validator only admits operational /etc paths",
          "# (crates/astermon-proto/src/envelope.rs ALLOWED_PREFIXES), so any",
          "# allowed_config_paths we set here could not exercise it safely.",
          "allowed_config_paths = []",
          "",
        ].join("\n"),
        { mode: 0o600 },
      );
      // The node resolves systemctl through PATH, so give it a shim first.
      const seedFakeBin = path.join(tmp, "fake-bin");
      makeSystemctlShim(seedFakeBin, path.join(tmp, "fake-systemctl.log"));
      nodeProc = spawn(NODE_BIN, [
        "run",
        "--state-dir",
        nodeStateDir,
        "--policy",
        nodePolicyPath,
      ], {
        stdio: ["ignore", "pipe", "pipe"],
        env: nodeEnvWithShim(seedFakeBin),
      });
      const deadline = Date.now() + 12000;
      while (Date.now() < deadline) {
        const nodes = await api("GET", "/api/ops/nodes");
        const found = (nodes.items ?? []).find((n) => n.online);
        if (found) {
          liveNodeId = found.id;
          break;
        }
        await new Promise((r) => setTimeout(r, 150));
      }
      assert.ok(liveNodeId, "live node must come online");
    }

    return {
      baseUrl,
      tmp,
      dataDir,
      dbPath: path.join(dataDir, "astermon-hub.db"),
      cookie,
      csrf,
      username: "admin",
      password: "Admin-Password-123!",
      liveNodeId,
      api,
      hubLog: () => hubLog,
      stop: cleanup,
    };
  } catch (err) {
    cleanup();
    throw new Error(`${String(err?.message || err)}\n--- hub log tail ---\n${hubLog.slice(-2000)}`);
  }
}

// Inject the remaining demo entities directly into SQLite. This runs while the
// hub holds the database open in WAL mode; the hub reads these rows on the next
// request.
export function seedStaticEntities(hub, { liveNodeId } = {}) {
  const dbPath = hub.dbPath;
  const now = Date.now();
  const auditRows = [
    ["ops.enrollment_token.created", "ok", "Enrollment token created for db-01"],
    ["ops.node.enrolled", "ok", "Node db-01 enrolled"],
    ["ops.approval.requested", "pending", "service.restart requested on db-01"],
    ["ops.approval.approved", "ok", "admin approved service.restart on db-01"],
    ["ops.tool.call", "ok", "node_overview on web-01"],
  ];
  const py = `
import json, sqlite3, sys, hashlib
db = sqlite3.connect(sys.argv[1], timeout=20.0)
now = ${now}
UID = 1

def add_node(nid, label, status, version, last_seen, is_local=0):
    db.execute(
        "INSERT OR IGNORE INTO nodes (id, label, status, agent_version, supported_tools, last_seen_at, created_at, is_local) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        (nid, label, status, version, json.dumps(["node_overview","service_status","service_restart","disk_usage"]), last_seen, now - 86400000, is_local),
    )

add_node('node_db01', 'db-01', 'enrolled', '0.16.0', now - 120000)
add_node('node_edge01', 'edge-01', 'enrolled', '0.16.0', now - 40 * 1000)
add_node('node_old01', 'legacy-01', 'enrolled', '0.13.2', now - 60 * 1000)

# Pending approval against db-01
db.execute(
    "INSERT OR IGNORE INTO approvals (id, run_id, node_id, tool, tool_version, args_json, action_hash, risk_level, requested_by, status, created_at, expires_at) "
    "VALUES ('apr_seed_1', NULL, 'node_db01', 'service_restart', 1, ?, 'a1b2c3d4e5f60718293a4b5c6d7e8f90', 'high', ?, 'pending', ?, ?)",
    (json.dumps({"unit": "postgresql.service"}), UID, now - 60000, now + 900000),
)

prev = "GENESIS"
for i, (etype, status, summary) in enumerate(${JSON.stringify(auditRows)}):
    ts = now - (len(${JSON.stringify(auditRows)}) - i) * 60000
    entry = {
        "action_hash": None,
        "approval_id": None,
        "event_type": etype,
        "node_id": "node_db01",
        "prev_hash": prev,
        "run_id": None,
        "status": status,
        "summary": summary,
        "tool": None,
        "ts": ts,
        "user_id": UID,
    }
    canon = json.dumps(entry, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    h = hashlib.sha256(canon.encode("utf-8")).hexdigest()
    db.execute(
        "INSERT INTO ops_audit (ts, user_id, run_id, node_id, tool, action_hash, approval_id, event_type, status, summary, prev_hash, hash) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (ts, UID, None, "node_db01", None, None, None, etype, status, summary, prev, h),
    )
    prev = h

db.commit()
`;
  execFileSync("python3", ["-", dbPath], { input: py, stdio: ["pipe", "inherit", "inherit"] });
  void liveNodeId;
}
