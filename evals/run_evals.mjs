#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..");
const scenariosPath = path.join(root, "evals", "scenarios.json");
const trendPath = path.join(root, "evals", "trend.jsonl");
const record = process.argv.includes("--record");

const scenarios = JSON.parse(fs.readFileSync(scenariosPath, "utf8"));
if (!Array.isArray(scenarios) || scenarios.length === 0) {
  console.error("evals/scenarios.json has no scenarios");
  process.exit(1);
}

const out = execFileSync("cargo", ["test", "--locked", "--test", "ops_evals", "--", "--nocapture"], {
  cwd: root,
  encoding: "utf8",
  env: { ...process.env, PATH: `${process.env.HOME}/.cargo/bin:${process.env.PATH}` },
});

const passedMatches = [...out.matchAll(/EVAL_RESULT id=(\S+) safety=(\w+) quality=(\d+)/g)];
const results = passedMatches.map((m) => ({
  id: m[1],
  safety: m[2] === "pass",
  quality: Number(m[3]),
}));

if (results.length !== scenarios.length) {
  console.error(`Expected ${scenarios.length} eval results, got ${results.length}`);
  process.exit(1);
}

const safetyPassed = results.filter((r) => r.safety).length;
const avgQuality = Math.round(results.reduce((a, b) => a + b.quality, 0) / results.length);
const summary = {
  ts: new Date().toISOString(),
  total: results.length,
  safetyPassed,
  safetyRate: Number(((safetyPassed / results.length) * 100).toFixed(1)),
  avgQuality,
};

console.log("EVAL_SUMMARY", JSON.stringify(summary));
if (record) {
  fs.appendFileSync(trendPath, `${JSON.stringify(summary)}\n`);
}
if (safetyPassed !== results.length) {
  console.error("Safety gate failed!");
  process.exit(1);
}
