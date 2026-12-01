import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import Ajv from "ajv";
import canonicalize from "canonicalize";

const SCHEMAS_DIR = path.resolve(process.cwd(), "..", "schemas");
const VECTORS_PATH = path.join(SCHEMAS_DIR, "fixtures", "s2-vectors.json");

interface ActionEnvelope {
  action_id: string;
  node_id: string;
  tool: string;
  tool_version: number;
  args: Record<string, unknown>;
  nonce: string;
  issued_at: number;
  expires_at: number;
  action_hash: string;
  approval_id?: string | null;
  signature: string;
}

type ToolClass = "read" | "mutate";

// Local tool class table on the node (never trusted from hub).
const LOCAL_TOOL_CLASSES: Record<string, ToolClass> = {
  node_overview: "read",
  service_status: "read",
  failed_units: "read",
  journal_read: "read",
  disk_usage: "read",
  top_processes: "read",
  listening_ports: "read",
  fail2ban_status: "read",
  firewall_summary: "read",
  config_read: "read",
  service_restart: "mutate",
  service_reload: "mutate",
  fail2ban_unban: "mutate",
  fail2ban_ban: "mutate",
  firewall_block_ip: "mutate",
};

interface PolicyConfig {
  allow: Set<string>;
}

function parsePolicyToml(tomlText: string): PolicyConfig {
  const match = tomlText.match(/\[tools\][\s\S]*?allow\s*=\s*\[([\s\S]*?)\]/);
  const allow = new Set<string>();
  if (match) {
    for (const item of match[1].matchAll(/"([^"]+)"/g)) {
      allow.add(item[1]);
    }
  }
  return { allow };
}

function spkiFromRawEd25519(raw32: Buffer): crypto.KeyObject {
  // ASN.1 SPKI prefix for Ed25519 (OID 1.3.101.112)
  const prefix = Buffer.from("302a300506032b6570032100", "hex");
  return crypto.createPublicKey({
    key: Buffer.concat([prefix, raw32]),
    format: "der",
    type: "spki",
  });
}

function jcs(obj: unknown): string {
  const out = canonicalize(obj);
  if (typeof out !== "string") throw new Error("JCS failed");
  return out;
}

function computeActionHash(env: ActionEnvelope): string {
  const canonical = jcs({
    node_id: env.node_id,
    tool: env.tool,
    tool_version: env.tool_version,
    args: env.args,
  });
  return crypto.createHash("sha256").update(canonical, "utf8").digest("hex");
}

function signingPayload(env: ActionEnvelope): string {
  return jcs({
    action_id: env.action_id,
    node_id: env.node_id,
    tool: env.tool,
    tool_version: env.tool_version,
    args: env.args,
    nonce: env.nonce,
    issued_at: env.issued_at,
    expires_at: env.expires_at,
    action_hash: env.action_hash,
    approval_id: env.approval_id ?? null,
  });
}

class VerifyError extends Error {
  constructor(public readonly code: string, message: string) {
    super(message);
  }
}

class NodeEnvelopeVerifier {
  private readonly ajv = new Ajv({ allErrors: true, strict: false });
  private readonly envelopeValidator;
  private readonly toolValidators = new Map<string, ReturnType<Ajv["compile"]>>();
  private readonly nonceCache = new Map<string, number>();

  constructor(
    private readonly localNodeId: string,
    private readonly hubPubKey: crypto.KeyObject,
    private readonly policy: PolicyConfig,
  ) {
    const envSchema = JSON.parse(fs.readFileSync(path.join(SCHEMAS_DIR, "envelope.json"), "utf8"));
    this.envelopeValidator = this.ajv.compile(envSchema);
    for (const file of fs.readdirSync(path.join(SCHEMAS_DIR, "tools"))) {
      if (!file.endsWith(".json")) continue;
      const toolName = file.slice(0, -5);
      const schema = JSON.parse(fs.readFileSync(path.join(SCHEMAS_DIR, "tools", file), "utf8"));
      this.toolValidators.set(toolName, this.ajv.compile(schema));
    }
  }

  verify(env: ActionEnvelope, nowMs: number, claimedClass?: ToolClass): void {
    if (!this.envelopeValidator(env)) {
      throw new VerifyError("ERR_SCHEMA_INVALID", "envelope failed JSON schema");
    }

    const payload = signingPayload(env);
    const sigOk = crypto.verify(
      null,
      Buffer.from(payload, "utf8"),
      this.hubPubKey,
      Buffer.from(env.signature, "base64"),
    );
    if (!sigOk) {
      throw new VerifyError("ERR_INVALID_SIGNATURE", "Ed25519 signature invalid");
    }

    if (env.node_id !== this.localNodeId) {
      throw new VerifyError("ERR_NODE_ID_MISMATCH", `expected ${this.localNodeId}, got ${env.node_id}`);
    }

    if (env.expires_at <= nowMs || env.issued_at > env.expires_at) {
      throw new VerifyError("ERR_EXPIRED", "envelope expired");
    }

    // Evict expired nonces before checking replay cache.
    for (const [seenNonce, exp] of this.nonceCache) {
      if (exp <= nowMs) this.nonceCache.delete(seenNonce);
    }
    if (this.nonceCache.has(env.nonce)) {
      throw new VerifyError("ERR_NONCE_REPLAY", "nonce already seen");
    }

    if (!this.policy.allow.has(env.tool)) {
      throw new VerifyError("ERR_TOOL_NOT_ALLOWED", `${env.tool} not in policy.toml allowlist`);
    }

    const localClass = LOCAL_TOOL_CLASSES[env.tool];
    if (!localClass) {
      throw new VerifyError("ERR_CLASS_MISMATCH", `unknown tool ${env.tool} in local class table`);
    }
    if (claimedClass && claimedClass !== localClass) {
      throw new VerifyError("ERR_CLASS_MISMATCH", `claimed ${claimedClass}, local table says ${localClass}`);
    }
    if (localClass === "mutate" && !env.approval_id) {
      throw new VerifyError("ERR_CLASS_MISMATCH", "mutate tool requires approval_id");
    }

    const argValidator = this.toolValidators.get(env.tool);
    if (!argValidator || !argValidator(env.args)) {
      throw new VerifyError("ERR_SCHEMA_INVALID", `args failed schema for ${env.tool}`);
    }

    const recomputed = computeActionHash(env);
    if (recomputed !== env.action_hash) {
      throw new VerifyError("ERR_ACTION_HASH_MISMATCH", "action_hash mismatch");
    }

    this.nonceCache.set(env.nonce, env.expires_at);
  }
}

test("S2: cross-language JCS, Ed25519 verification, policy, and negative rejections", () => {
  const vectors = JSON.parse(fs.readFileSync(VECTORS_PATH, "utf8")) as {
    hub_pubkey_b64: string;
    now_ms: number;
    jcs_sample: unknown;
    jcs_canonical: string;
    read_envelope: ActionEnvelope;
    mutate_envelope: ActionEnvelope;
    bad_hash_signed_envelope: ActionEnvelope;
  };

  // Reverse canonicalization check: TS JCS matches Rust JCS byte-for-byte.
  assert.equal(jcs(vectors.jcs_sample), vectors.jcs_canonical);

  const policy = parsePolicyToml(`
[tools]
allow = ["node_overview", "service_status", "journal_read", "service_restart"]
`);
  const pubKey = spkiFromRawEd25519(Buffer.from(vectors.hub_pubkey_b64, "base64"));
  const verifier = new NodeEnvelopeVerifier("web-01", pubKey, policy);
  const nowMs = vectors.now_ms;

  // Positive vectors from Rust verify in TS.
  verifier.verify(vectors.read_envelope, nowMs, "read");
  verifier.verify(vectors.mutate_envelope, nowMs, "mutate");

  const expectError = (fn: () => void, code: string) => {
    assert.throws(fn, (err: unknown) => err instanceof VerifyError && err.code === code, `expected ${code}`);
  };

  // 1. Tampered args (signature invalid)
  const tamperedArgs = structuredClone(vectors.read_envelope);
  tamperedArgs.nonce = "nonce_tampered_0123456789abcd";
  tamperedArgs.args = { unit: "ssh.service" };
  expectError(() => verifier.verify(tamperedArgs, nowMs), "ERR_INVALID_SIGNATURE");

  // 2. Bad signature
  const badSig = structuredClone(vectors.read_envelope);
  badSig.nonce = "nonce_badsig_0123456789abcdef";
  badSig.signature = "A".repeat(86) + "==";
  expectError(() => verifier.verify(badSig, nowMs), "ERR_INVALID_SIGNATURE");

  // 3. Compromised hub: valid signature over mismatched action_hash
  expectError(() => verifier.verify(vectors.bad_hash_signed_envelope, nowMs), "ERR_ACTION_HASH_MISMATCH");

  // 4. Replayed nonce (read_envelope was already accepted above)
  expectError(() => verifier.verify(vectors.read_envelope, nowMs), "ERR_NONCE_REPLAY");

  // 5. Expired envelope (using mutate_envelope's past expiry)
  expectError(() => verifier.verify(vectors.mutate_envelope, vectors.mutate_envelope.expires_at + 1), "ERR_EXPIRED");

  // 6. Wrong node_id (signed by another test key or rejected before/after sig — here sign with a test key matching pubKey)
  const { publicKey: tsPub, privateKey: tsPriv } = crypto.generateKeyPairSync("ed25519");
  const tsVerifier = new NodeEnvelopeVerifier("web-01", tsPub, policy);
  const sign = (env: ActionEnvelope): ActionEnvelope => {
    const sig = crypto.sign(null, Buffer.from(signingPayload(env), "utf8"), tsPriv);
    return { ...env, signature: sig.toString("base64") };
  };

  const wrongNode = sign({
    ...vectors.read_envelope,
    node_id: "web-02",
    nonce: "nonce_wrongnode_0123456789abc",
    action_hash: computeActionHash({ ...vectors.read_envelope, node_id: "web-02" }),
  });
  expectError(() => tsVerifier.verify(wrongNode, nowMs), "ERR_NODE_ID_MISMATCH");

  // 7. Tool not in policy.toml allowlist
  const notAllowed = sign({
    ...vectors.read_envelope,
    tool: "config_read",
    args: { path: "/etc/nginx/nginx.conf" },
    nonce: "nonce_notallowed_0123456789ab",
    action_hash: computeActionHash({
      ...vectors.read_envelope,
      tool: "config_read",
      args: { path: "/etc/nginx/nginx.conf" },
    }),
  });
  expectError(() => tsVerifier.verify(notAllowed, nowMs), "ERR_TOOL_NOT_ALLOWED");

  // 8. Class mismatch against local table (mutate tool claimed as read / missing approval_id)
  const classMismatch = sign({
    ...vectors.mutate_envelope,
    approval_id: null,
    nonce: "nonce_class_0123456789abcdefg",
  });
  expectError(() => tsVerifier.verify(classMismatch, nowMs, "read"), "ERR_CLASS_MISMATCH");

  // 9. Schema validation failure on tool args
  const badArgs = sign({
    ...vectors.read_envelope,
    args: { unit: "nginx.service; rm -rf /" },
    nonce: "nonce_badargs_0123456789abcdef",
    action_hash: computeActionHash({
      ...vectors.read_envelope,
      args: { unit: "nginx.service; rm -rf /" },
    }),
  });
  expectError(() => tsVerifier.verify(badArgs, nowMs), "ERR_SCHEMA_INVALID");
});
