import assert from "node:assert/strict";
import test from "node:test";
import { fullDeployUrl, STUDIO_COMMANDS } from "../src/apps/studio/index";

test("Sandbox Studio formats /app/<slug> URLs and exposes AI control commands", () => {
  assert.equal(fullDeployUrl("https://astermon.example.com/", "/app/portfolio/"), "https://astermon.example.com/app/portfolio/");
  assert.equal(fullDeployUrl("https://astermon.example.com", "app/demo/"), "https://astermon.example.com/app/demo/");
  const ids = STUDIO_COMMANDS.map((c) => c.id);
  assert.ok(ids.includes("project.create"));
  assert.ok(ids.includes("project.start"));
  assert.ok(ids.includes("project.deploy"));
  assert.ok(ids.includes("project.package"));
});
