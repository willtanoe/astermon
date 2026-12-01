import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";

const mode = process.argv[2] || "baseline";
const workDir = fs.mkdtempSync("/tmp/opencode-trace-");
fs.chmodSync(workDir, 0o755);
const binDir = path.join(workDir, "bin");
const homeDir = path.join(workDir, "home");
const projDir = path.join(workDir, "project");
fs.mkdirSync(binDir, { recursive: true });
fs.mkdirSync(homeDir, { recursive: true });
fs.mkdirSync(projDir, { recursive: true });

const pkgBin = fs
  .readdirSync(path.resolve("spikes/s1/node_modules"))
  .filter((d) => d.startsWith("opencode-"))
  .map((d) => path.resolve("spikes/s1/node_modules", d, "bin", "opencode"))
  .find((p) => fs.existsSync(p));
if (!pkgBin) throw new Error("native opencode binary not found");

const ocBin = path.join(binDir, "opencode");
fs.copyFileSync(pkgBin, ocBin);
fs.chmodSync(ocBin, 0o755);
fs.chownSync(homeDir, 65534, 65534);
fs.chownSync(projDir, 65534, 65534);

function readBody(req) {
  return new Promise((resolve) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
  });
}

const mcpServer = http.createServer(async (req, res) => {
  const raw = await readBody(req);
  const rpc = JSON.parse(raw || "{}");
  const reply = (result) =>
    res.writeHead(200, { "Content-Type": "application/json" }).end(
      JSON.stringify({ jsonrpc: "2.0", id: rpc.id ?? null, result }),
    );
  if (rpc.method === "initialize") {
    return reply({
      protocolVersion: "2024-11-05",
      capabilities: { tools: {} },
      serverInfo: { name: "astermon-tools", version: "0.1.0" },
    });
  }
  if (rpc.method === "notifications/initialized") return res.writeHead(202).end();
  if (rpc.method === "tools/list") {
    return reply({
      tools: [
        { name: "astermon_read_stub", description: "read", inputSchema: { type: "object", properties: {} } },
      ],
    });
  }
  if (rpc.method === "tools/call") {
    return reply({ content: [{ type: "text", text: "ok" }] });
  }
  res.writeHead(404).end();
});

const llmServer = http.createServer(async (req, res) => {
  const body = JSON.parse((await readBody(req)) || "{}");
  if (body.stream) {
    res.writeHead(200, { "Content-Type": "text/event-stream" });
    res.write(
      `data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", choices: [{ index: 0, delta: { role: "assistant", content: "ok" }, finish_reason: null }] })}\n\n`,
    );
    res.write(
      `data: ${JSON.stringify({ id: "c1", object: "chat.completion.chunk", choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })}\n\n`,
    );
    res.write("data: [DONE]\n\n");
    return res.end();
  }
  res.writeHead(200, { "Content-Type": "application/json" }).end(
    JSON.stringify({ id: "c1", object: "chat.completion", choices: [{ index: 0, message: { role: "assistant", content: "ok" }, finish_reason: "stop" }] }),
  );
});

await new Promise((r) => mcpServer.listen(0, "127.0.0.1", r));
await new Promise((r) => llmServer.listen(0, "127.0.0.1", r));
const mcpPort = mcpServer.address().port;
const llmPort = llmServer.address().port;

const ocProbe = http.createServer();
await new Promise((r) => ocProbe.listen(0, "127.0.0.1", r));
const ocPort = ocProbe.address().port;
await new Promise((r) => ocProbe.close(r));

const ocConfig = {
  $schema: "https://opencode.ai/config.json",
  autoupdate: false,
  model: "astermon-custom/test-model",
  disabled_providers: ["opencode", "anthropic", "openai", "google"],
  ...(mode === "isolated-extra" ? { share: "disabled" } : {}),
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
  provider: {
    "astermon-custom": {
      npm: "@ai-sdk/openai-compatible",
      name: "Astermon Custom",
      options: {
        baseURL: "{env:ASTERMON_LLM_BASE_URL}",
        apiKey: "{env:ASTERMON_LLM_API_KEY}",
      },
      models: { "test-model": { name: "Test Model" } },
    },
  },
  mcp: {
    "astermon-tools": {
      type: "remote",
      url: `http://127.0.0.1:${mcpPort}/mcp`,
    },
  },
};

const ocConfigPath = path.join(workDir, "opencode.json");
fs.writeFileSync(ocConfigPath, JSON.stringify(ocConfig, null, 2));
fs.chmodSync(ocConfigPath, 0o644);

const pcapPath = path.join(workDir, "trace.pcap");
const stracePath = path.join(workDir, "strace.log");

const tcpdumpProc = spawn("tcpdump", ["-i", "any", "-U", "-w", pcapPath, "port 53 or port 443"], {
  stdio: "ignore",
});
await new Promise((r) => setTimeout(r, 400));

const env = {
  PATH: "/usr/local/bin:/usr/bin:/bin",
  HOME: homeDir,
  XDG_CONFIG_HOME: path.join(homeDir, ".config"),
  XDG_DATA_HOME: path.join(homeDir, ".local", "share"),
  XDG_STATE_HOME: path.join(homeDir, ".local", "state"),
  XDG_CACHE_HOME: path.join(homeDir, ".cache"),
  OPENCODE_CONFIG: ocConfigPath,
  OPENCODE_DISABLE_AUTOUPDATE: "true",
  ASTERMON_LLM_BASE_URL: `http://127.0.0.1:${llmPort}/v1`,
  ASTERMON_LLM_API_KEY: "test-key",
};
if (mode !== "allow-models-fetch") {
  env.OPENCODE_DISABLE_MODELS_FETCH = "true";
}
if (mode === "isolated-extra") {
  env.OPENCODE_DISABLE_LSP_DOWNLOAD = "true";
  env.OPENCODE_DISABLE_DEFAULT_PLUGINS = "true";
}

const useStrace = process.env.NO_STRACE !== "1";
const ocProc = useStrace
  ? spawn(
      "strace",
      [
        "-u",
        "nobody",
        "-f",
        "-e",
        "trace=connect",
        "-o",
        stracePath,
        ocBin,
        "serve",
        "--pure",
        "--hostname",
        "127.0.0.1",
        "--port",
        String(ocPort),
      ],
      { cwd: projDir, env },
    )
  : spawn(
      ocBin,
      ["serve", "--pure", "--hostname", "127.0.0.1", "--port", String(ocPort)],
      { cwd: projDir, uid: 65534, gid: 65534, env },
    );

try {
  for (let i = 0; i < 40; i++) {
    try {
      const r = await fetch(`http://127.0.0.1:${ocPort}/config`);
      if (r.ok) break;
    } catch {}
    await new Promise((r) => setTimeout(r, 250));
  }

  const ssStartup = execFileSync("ss", ["-tnp"], { encoding: "utf8" })
    .split("\n")
    .filter((l) => l.includes("opencode") && !l.includes("127.0.0.1:"))
    .join("\n");

  const sessRes = await fetch(`http://127.0.0.1:${ocPort}/session`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ title: "trace" }),
  });
  const sess = await sessRes.json();

  await fetch(`http://127.0.0.1:${ocPort}/session/${sess.id}/message`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    signal: AbortSignal.timeout(15000),
    body: JSON.stringify({ parts: [{ type: "text", text: "hi" }] }),
  });

  const ssMessage = execFileSync("ss", ["-tnp"], { encoding: "utf8" })
    .split("\n")
    .filter((l) => l.includes("opencode") && !l.includes("127.0.0.1:"))
    .join("\n");

  ocProc.kill("SIGKILL");
  await new Promise((r) => setTimeout(r, 300));
  tcpdumpProc.kill("SIGINT");
  await new Promise((r) => setTimeout(r, 400));

  const dnsOut = execFileSync(
    "tshark",
    ["-r", pcapPath, "-Y", "dns.qry.name", "-T", "fields", "-e", "frame.time_relative", "-e", "dns.qry.name"],
    { encoding: "utf8" },
  ).trim();
  const sniOut = execFileSync(
    "tshark",
    ["-r", pcapPath, "-Y", "tls.handshake.extensions_server_name", "-T", "fields", "-e", "frame.time_relative", "-e", "ip.dst", "-e", "tcp.dstport", "-e", "tls.handshake.extensions_server_name"],
    { encoding: "utf8" },
  ).trim();
  const straceRaw = useStrace && fs.existsSync(stracePath) ? fs.readFileSync(stracePath, "utf8") : "";
  const externalConnects = straceRaw
    .split("\n")
    .filter((l) => l.includes("sin_port=htons(443)") || l.includes("sin_port=htons(53)"))
    .slice(0, 20);

  console.log(JSON.stringify({ mode, ssStartup, ssMessage, dnsOut, sniOut, externalConnects }, null, 2));
} finally {
  ocProc.kill("SIGKILL");
  tcpdumpProc.kill("SIGKILL");
  mcpServer.closeAllConnections();
  llmServer.closeAllConnections();
  mcpServer.close();
  llmServer.close();
  fs.rmSync(workDir, { recursive: true, force: true });
  process.exit(0);
}
