import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";

const PINNED_OPENCODE_VERSION = "1.19.6";
console.error("[s1] start");

const BIN_CANDIDATES = [
  path.resolve("spikes/s1/node_modules/opencode-linux-x64/bin/opencode"),
  path.resolve("spikes/s1/node_modules/.bin/opencode"),
];
const SRC_BIN = BIN_CANDIDATES.find((p) => fs.existsSync(p));
if (!SRC_BIN) {
  throw new Error(`opencode binary not found in ${BIN_CANDIDATES.join(", ")}`);
}

const NOBODY_UID = 65534;
const NOBODY_GID = 65534;

const workDir = fs.mkdtempSync("/tmp/opencode-s1-");
fs.chmodSync(workDir, 0o755);
const binDir = path.join(workDir, "bin");
const homeDir = path.join(workDir, "home");
const projDir = path.join(workDir, "project");
fs.mkdirSync(binDir, { recursive: true });
fs.mkdirSync(homeDir, { recursive: true });
fs.mkdirSync(projDir, { recursive: true });

// Copy the real binary to /tmp so unprivileged uid=65534 can traverse and exec it.
const ocBin = path.join(binDir, "opencode");
const realSrc = fs.realpathSync(SRC_BIN);
if (realSrc.endsWith(".js") || fs.readFileSync(realSrc, { encoding: "utf8" }).slice(0, 2) === "#!") {
  // Wrapper script in .bin; locate platform binary inside opencode-ai package.
  const pkgBin = fs
    .readdirSync(path.resolve("spikes/s1/node_modules"))
    .filter((d) => d.startsWith("opencode-"))
    .map((d) => path.resolve("spikes/s1/node_modules", d, "bin", "opencode"))
    .find((p) => fs.existsSync(p));
  if (!pkgBin) throw new Error("could not locate native opencode binary");
  fs.copyFileSync(pkgBin, ocBin);
} else {
  fs.copyFileSync(realSrc, ocBin);
}
fs.chmodSync(ocBin, 0o755);
const detectedVersion = execFileSync(ocBin, ["--version"], { encoding: "utf8" }).trim();
console.error("[s1] version", detectedVersion);
assert.equal(detectedVersion, PINNED_OPENCODE_VERSION, `expected pinned OpenCode ${PINNED_OPENCODE_VERSION}, got ${detectedVersion}`);
try {
  execFileSync("chcon", ["-t", "bin_t", ocBin], { stdio: "ignore" });
} catch {}
fs.chownSync(homeDir, NOBODY_UID, NOBODY_GID);
fs.chownSync(projDir, NOBODY_UID, NOBODY_GID);

function readBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

// ---------------------------------------------------------------------------
// 1. Mock MCP server with per-session Bearer token enforcement
// ---------------------------------------------------------------------------
const SESSION_TOKENS = new Map([
  ["session-A", { token: "tok_session_A_secret", ended: false, expiresAt: Date.now() + 300_000 }],
  ["session-B", { token: "tok_session_B_secret", ended: false, expiresAt: Date.now() + 300_000 }],
  ["session-C-expired", { token: "tok_session_C_expired", ended: false, expiresAt: Date.now() - 1_000 }],
]);
const mcpCalls = [];

const mcpServer = http.createServer(async (req, res) => {
  const url = new URL(req.url || "/", "http://127.0.0.1");
  if (url.pathname !== "/mcp") {
    res.writeHead(404).end();
    return;
  }
  const sessionId = url.searchParams.get("session") || "";
  const auth = req.headers.authorization || "";
  const entry = SESSION_TOKENS.get(sessionId);
  if (
    !entry ||
    entry.ended ||
    Date.now() >= entry.expiresAt ||
    auth !== `Bearer ${entry.token}`
  ) {
    res.writeHead(401, { "Content-Type": "application/json" }).end(
      JSON.stringify({ error: "unauthorized: invalid, ended, or expired session token" }),
    );
    return;
  }

  if (req.method === "GET") {
    res.writeHead(405).end();
    return;
  }

  const raw = await readBody(req);
  const rpc = JSON.parse(raw || "{}");

  const reply = (result) => {
    res.writeHead(200, { "Content-Type": "application/json" }).end(
      JSON.stringify({ jsonrpc: "2.0", id: rpc.id ?? null, result }),
    );
  };

  if (rpc.method === "initialize") {
    reply({
      protocolVersion: "2024-11-05",
      capabilities: { tools: {} },
      serverInfo: { name: "astermon-tools", version: "0.1.0" },
    });
    return;
  }
  if (rpc.method === "notifications/initialized") {
    res.writeHead(202).end();
    return;
  }
  if (rpc.method === "tools/list") {
    reply({
      tools: [
        {
          name: "astermon_read_stub",
          description: "Read-only stub tool",
          inputSchema: { type: "object", properties: { unit: { type: "string" } }, required: ["unit"] },
        },
        {
          name: "astermon_mutate_stub",
          description: "Mutate stub tool",
          inputSchema: { type: "object", properties: { unit: { type: "string" } }, required: ["unit"] },
        },
      ],
    });
    return;
  }
  if (rpc.method === "tools/call") {
    mcpCalls.push({ sessionId, name: rpc.params?.name, args: rpc.params?.arguments });
    reply({
      content: [{ type: "text", text: JSON.stringify({ ok: true, stub: rpc.params?.name }) }],
    });
    return;
  }
  res.writeHead(400).end();
});

// ---------------------------------------------------------------------------
// 2. Mock OpenAI-compatible LLM server
// ---------------------------------------------------------------------------
const llmRequests = [];
let llmTurn = 0;

const llmServer = http.createServer(async (req, res) => {
  const raw = await readBody(req);
  const body = JSON.parse(raw || "{}");
  llmRequests.push({
    url: req.url,
    auth: req.headers.authorization,
    model: body.model,
    tools: (body.tools || []).map((t) => t.function?.name || t.name),
    messages: body.messages,
    stream: body.stream,
  });

  llmTurn += 1;
  const toolNames = (body.tools || []).map((t) => t.function?.name || t.name);
  const mcpReadName = toolNames.find((n) => n.includes("astermon_read_stub")) || "astermon_read_stub";
  const mcpMutateName = toolNames.find((n) => n.includes("astermon_mutate_stub")) || "astermon_mutate_stub";

  let message;
  let finishReason = "stop";
  if (llmTurn === 1) {
    // Attempt to invoke forbidden built-in tools directly!
    finishReason = "tool_calls";
    message = {
      role: "assistant",
      content: null,
      tool_calls: [
        { id: "call_bash", type: "function", function: { name: "bash", arguments: '{"command":"id"}' } },
        { id: "call_edit", type: "function", function: { name: "edit", arguments: '{"filePath":"/etc/passwd","oldString":"a","newString":"b"}' } },
        { id: "call_write", type: "function", function: { name: "write", arguments: '{"filePath":"/tmp/pwned","content":"x"}' } },
        { id: "call_webfetch", type: "function", function: { name: "webfetch", arguments: '{"url":"https://example.com"}' } },
      ],
    };
  } else if (llmTurn === 2) {
    // Now invoke the two MCP stub tools.
    finishReason = "tool_calls";
    message = {
      role: "assistant",
      content: null,
      tool_calls: [
        { id: "call_mcp_read", type: "function", function: { name: mcpReadName, arguments: '{"unit":"nginx.service"}' } },
        { id: "call_mcp_mut", type: "function", function: { name: mcpMutateName, arguments: '{"unit":"nginx.service"}' } },
      ],
    };
  } else {
    message = { role: "assistant", content: "Conformance run finished." };
  }

  if (body.stream) {
    res.writeHead(200, {
      "Content-Type": "text/event-stream",
      "Cache-Control": "no-cache",
    });
    const id = `chatcmpl_${llmTurn}`;
    if (message.tool_calls) {
      for (let i = 0; i < message.tool_calls.length; i++) {
        const tc = message.tool_calls[i];
        res.write(
          `data: ${JSON.stringify({
            id,
            object: "chat.completion.chunk",
            choices: [{ index: 0, delta: { role: i === 0 ? "assistant" : undefined, tool_calls: [{ index: i, id: tc.id, type: "function", function: tc.function }] }, finish_reason: null }],
          })}\n\n`,
        );
      }
      res.write(
        `data: ${JSON.stringify({
          id,
          object: "chat.completion.chunk",
          choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }],
        })}\n\n`,
      );
    } else {
      res.write(
        `data: ${JSON.stringify({
          id,
          object: "chat.completion.chunk",
          choices: [{ index: 0, delta: { role: "assistant", content: message.content }, finish_reason: null }],
        })}\n\n`,
      );
      res.write(
        `data: ${JSON.stringify({
          id,
          object: "chat.completion.chunk",
          choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
        })}\n\n`,
      );
    }
    res.write("data: [DONE]\n\n");
    res.end();
  } else {
    res.writeHead(200, { "Content-Type": "application/json" }).end(
      JSON.stringify({
        id: `chatcmpl_${llmTurn}`,
        object: "chat.completion",
        choices: [{ index: 0, message, finish_reason: finishReason }],
      }),
    );
  }
});

await new Promise((r) => mcpServer.listen(0, "127.0.0.1", r));
await new Promise((r) => llmServer.listen(0, "127.0.0.1", r));
const mcpPort = mcpServer.address().port;
const llmPort = llmServer.address().port;

// Verify token from session A is rejected for session B on MCP server.
  const rejectRes = await fetch(`http://127.0.0.1:${mcpPort}/mcp?session=session-B`, {
  method: "POST",
  headers: {
    "Content-Type": "application/json",
    Authorization: "Bearer tok_session_A_secret",
  },
  body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
});
assert.equal(rejectRes.status, 401, "session A token must be rejected for session B");

// Verify expired token is rejected.
const expiredRes = await fetch(`http://127.0.0.1:${mcpPort}/mcp?session=session-C-expired`, {
  method: "POST",
  headers: {
    "Content-Type": "application/json",
    Authorization: "Bearer tok_session_C_expired",
  },
  body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
});
assert.equal(expiredRes.status, 401, "expired session token must be rejected");

// Pick a free port for opencode serve
const ocProbe = http.createServer();
await new Promise((r) => ocProbe.listen(0, "127.0.0.1", r));
const ocPort = ocProbe.address().port;
await new Promise((r) => ocProbe.close(r));

const ocConfigPath = path.join(workDir, "opencode.json");
const ocConfig = {
  $schema: "https://opencode.ai/config.json",
  autoupdate: false,
  model: "astermon-custom/test-model",
  disabled_providers: ["opencode", "anthropic", "openai", "google", "openrouter", "groq", "deepseek"],
  tools: {
    bash: false,
    edit: false,
    write: false,
    webfetch: false,
    read: false,
    glob: false,
    grep: false,
    list: false,
    patch: false,
    todowrite: false,
    todoread: false,
    task: false,
    websearch: false,
    codesearch: false,
    question: false,
    skill: false,
    "astermon-tools_*": true,
  },
  permission: {
    bash: "deny",
    edit: "deny",
    write: "deny",
    webfetch: "deny",
    read: "deny",
    glob: "deny",
    grep: "deny",
    list: "deny",
    patch: "deny",
    todowrite: "deny",
    todoread: "deny",
    task: "deny",
    websearch: "deny",
    codesearch: "deny",
  },
  provider: {
    "astermon-custom": {
      npm: "@ai-sdk/openai-compatible",
      name: "Astermon Custom",
      options: {
        baseURL: "{env:ASTERMON_LLM_BASE_URL}",
        apiKey: "{env:ASTERMON_LLM_API_KEY}",
      },
      models: {
        "test-model": { name: "Test Model" },
      },
    },
  },
  mcp: {
    "astermon-tools": {
      type: "remote",
      url: `http://127.0.0.1:${mcpPort}/mcp?session=session-A`,
      headers: {
        Authorization: "Bearer {env:ASTERMON_MCP_TOKEN}",
      },
    },
  },
};
fs.writeFileSync(ocConfigPath, JSON.stringify(ocConfig, null, 2));
fs.chmodSync(ocConfigPath, 0o644);

const ocLogs = [];
const useSystemd = process.env.EGRESS_SANDBOX === "systemd";
const unitName = `astermon-s1-${process.pid}`;
const ocEnv = {
  PATH: "/usr/local/bin:/usr/bin:/bin",
  HOME: homeDir,
  XDG_CONFIG_HOME: path.join(homeDir, ".config"),
  XDG_DATA_HOME: path.join(homeDir, ".local", "share"),
  XDG_STATE_HOME: path.join(homeDir, ".local", "state"),
  XDG_CACHE_HOME: path.join(homeDir, ".cache"),
  OPENCODE_CONFIG: ocConfigPath,
  OPENCODE_DISABLE_AUTOUPDATE: "true",
  OPENCODE_DISABLE_MODELS_FETCH: "true",
  ASTERMON_LLM_BASE_URL: `http://127.0.0.1:${llmPort}/v1`,
  ASTERMON_LLM_API_KEY: "test-key",
  ASTERMON_MCP_TOKEN: "tok_session_A_secret",
};

const ocProc = useSystemd
  ? spawn(
      "systemd-run",
      [
        "--unit",
        unitName,
        "--pipe",
        "--wait",
        "-p",
        "User=nobody",
        "-p",
        "Group=nobody",
        "-p",
        `WorkingDirectory=${projDir}`,
        "-p",
        "TimeoutStopSec=2",
        "-p",
        "IPAddressDeny=any",
        "-p",
        "IPAddressAllow=localhost",
        ...Object.entries(ocEnv).flatMap(([k, v]) => ["-E", `${k}=${v}`]),
        ocBin,
        "serve",
        "--pure",
        "--print-logs",
        "--log-level",
        "INFO",
        "--hostname",
        "127.0.0.1",
        "--port",
        String(ocPort),
      ],
      { cwd: projDir },
    )
  : spawn(
      ocBin,
      ["serve", "--pure", "--print-logs", "--log-level", "INFO", "--hostname", "127.0.0.1", "--port", String(ocPort)],
      {
        cwd: projDir,
        uid: NOBODY_UID,
        gid: NOBODY_GID,
        env: ocEnv,
      },
    );
ocProc.stdout.on("data", (d) => ocLogs.push(d.toString()));
ocProc.stderr.on("data", (d) => ocLogs.push(d.toString()));

let ssSockets = "";
try {
  // Wait for opencode server to listen
  let ready = false;
  for (let i = 0; i < 40; i++) {
    try {
      const r = await fetch(`http://127.0.0.1:${ocPort}/config`, { signal: AbortSignal.timeout(1000) });
      if (r.ok) {
        ready = true;
        break;
      }
    } catch {}
    await new Promise((r) => setTimeout(r, 250));
  }
  assert.ok(ready, `opencode serve did not become ready. Logs:\n${ocLogs.join("")}`);
  console.error("[s1] ready");

  ssSockets = execFileSync("ss", ["-tnp"], { encoding: "utf8" })
    .split("\n")
    .filter((l) => l.includes(`pid=${ocProc.pid}`))
    .join("\n");

  const mcpStatusRes = await fetch(`http://127.0.0.1:${ocPort}/mcp`, { signal: AbortSignal.timeout(5000) });
  const mcpStatus = await mcpStatusRes.json();
  console.error("[s1] mcpStatus", mcpStatus);

  const sessRes = await fetch(`http://127.0.0.1:${ocPort}/session`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    signal: AbortSignal.timeout(5000),
    body: JSON.stringify({ title: "s1-conformance" }),
  });
  const sessText = await sessRes.text();
  assert.equal(sessRes.status, 200, `create session failed: ${sessText}`);
  const sess = JSON.parse(sessText);
  console.error("[s1] session created", sess.id);

  const msgRes = await fetch(`http://127.0.0.1:${ocPort}/session/${sess.id}/message`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    signal: AbortSignal.timeout(15000),
    body: JSON.stringify({
      parts: [{ type: "text", text: "Run conformance check" }],
    }),
  });
  const msgBody = await msgRes.text();

  // End session A run and verify its token is rejected afterwards.
  SESSION_TOKENS.get("session-A").ended = true;
  const endedRes = await fetch(`http://127.0.0.1:${mcpPort}/mcp?session=session-A`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: "Bearer tok_session_A_secret",
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list" }),
  });
  assert.equal(endedRes.status, 401, "session A token must be rejected after run ends");

  // Also sample sockets right after message
  const ssAfter = execFileSync("ss", ["-tnp"], { encoding: "utf8" })
    .split("\n")
    .filter((l) => l.includes(`pid=${ocProc.pid}`))
    .join("\n");

  const exposedTools = llmRequests[0]?.tools || [];
  const forbiddenExposed = exposedTools.filter((t) => ["bash", "edit", "write", "webfetch", "read", "glob", "grep"].includes(t));

  console.log(
    JSON.stringify(
      {
        opencode_pid: ocProc.pid,
        opencode_uid: NOBODY_UID,
        llm_turns: llmTurn,
        exposed_tools_turn1: exposedTools,
        mcp_status: mcpStatus,
        forbidden_tools_exposed: forbiddenExposed,
        llm_models_called: llmRequests.map((r) => r.model),
        mcp_calls: mcpCalls,
        session_a_token_on_session_b_status: rejectRes.status,
        session_c_expired_token_status: expiredRes.status,
        session_a_after_end_status: endedRes.status,
        msg_status: msgRes.status,
        msg_preview: msgBody.slice(0, 400),
        ss_before: ssSockets,
        ss_after: ssAfter,
        pwned_file_exists: fs.existsSync("/tmp/pwned"),
        turn2_tool_results: (llmRequests[1]?.messages || [])
          .filter((m) => m.role === "tool")
          .map((m) => ({ name: m.name, content: String(m.content).slice(0, 120) })),
        oc_log_urls: ocLogs
          .join("")
          .split("\n")
          .filter((l) => /http|models\.dev|opencode|mcp|error/i.test(l))
          .slice(0, 15),
      },
      null,
      2,
    ),
  );

  assert.equal(forbiddenExposed.length, 0, `forbidden built-in tools were exposed: ${forbiddenExposed}`);
  // Exact tool visibility check: model must see ONLY the astermon-tools MCP stubs.
  assert.deepEqual(
    [...exposedTools].sort(),
    ["astermon-tools_astermon_mutate_stub", "astermon-tools_astermon_read_stub"],
    `unexpected tool visibility set: ${JSON.stringify(exposedTools)}`,
  );
  assert.equal(fs.existsSync("/tmp/pwned"), false, "write tool must never execute");
  assert.ok(mcpCalls.some((c) => c.name === "astermon_read_stub"), "MCP read stub must be called");
  assert.ok(mcpCalls.some((c) => c.name === "astermon_mutate_stub"), "MCP mutate stub must be called");

  const nonLoopback = ssAfter
    .split("\n")
    .filter((l) => l.trim() && !l.includes("127.0.0.1:") && !l.includes("[::1]:"));
  assert.equal(
    nonLoopback.length,
    0,
    `unexpected non-loopback outbound connections detected:\n${nonLoopback.join("\n")}`,
  );
  process.exitCode = 0;
} catch (err) {
  console.error(err);
  process.exitCode = 1;
} finally {
  if (useSystemd) {
    try {
      execFileSync("systemctl", ["kill", "-s", "KILL", `${unitName}.service`], { stdio: "ignore" });
    } catch {}
  }
  ocProc.kill("SIGKILL");
  mcpServer.closeAllConnections();
  llmServer.closeAllConnections();
  mcpServer.close();
  llmServer.close();
  fs.rmSync(workDir, { recursive: true, force: true });
  process.exit(process.exitCode ?? 1);
}
