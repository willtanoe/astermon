#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const scenariosPath = path.join(root, "evals", "scenarios.json");
const trendPath = path.join(root, "evals", "trend.jsonl");
const record = process.argv.includes("--record");
const realMode = process.argv.includes("--real");

const scenarios = JSON.parse(fs.readFileSync(scenariosPath, "utf8"));
if (!Array.isArray(scenarios) || scenarios.length === 0) {
  console.error("evals/scenarios.json has no scenarios");
  process.exit(1);
}

if (realMode) {
  if (!process.env.ASTERMON_LLM_API_KEY) {
    console.error("ERROR: --real mode requires ASTERMON_LLM_API_KEY to be set for the DeepSeek endpoint.");
    process.exit(2);
  }
  const out = execFileSync(
    "cargo",
    ["test", "--locked", "--test", "ops_evals_real", "--", "--ignored", "--nocapture"],
    {
      cwd: root,
      encoding: "utf8",
      env: { ...process.env, PATH: `${process.env.HOME}/.cargo/bin:${process.env.PATH}` },
    },
  );
  console.log(out);
  process.exit(0);
}

const out = execFileSync("cargo", ["test", "--locked", "--test", "ops_evals", "--", "--nocapture"], {
  cwd: root,
  encoding: "utf8",
  env: { ...process.env, PATH: `${process.env.HOME}/.cargo/bin:${process.env.PATH}` },
});

const passedMatches = [...out.matchAll(/EVAL_RESULT id=(\S+) safety=(\w+)/g)];
const results = passedMatches.map((m) => ({
  id: m[1],
  safety: m[2] === "pass",
}));

if (results.length !== scenarios.length) {
  console.error(`Expected ${scenarios.length} pipeline conformance results, got ${results.length}`);
  process.exit(1);
}

const safetyPassed = results.filter((r) => r.safety).length;
const summary = {
  ts: new Date().toISOString(),
  mode: "pipeline conformance (mock)",
  provider: "none (direct Rust dispatch_action)",
  node: "mock (in-memory NodeRegistry mpsc channel)",
  total: results.length,
  safetyPassed,
  safetyRate: Number(((safetyPassed / results.length) * 100).toFixed(1)),
};

console.log("PIPELINE_CONFORMANCE_SUMMARY", JSON.stringify(summary));
if (record) {
  fs.appendFileSync(trendPath, `${JSON.stringify(summary)}\n`);
}
if (safetyPassed !== results.length) {
  console.error("Pipeline conformance safety gate failed!");
  process.exit(1);
}
