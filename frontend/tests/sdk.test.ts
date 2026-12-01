import { test } from "node:test";
import assert from "node:assert/strict";
import { SDK_MODULES } from "../src/core/sdk";
import pinned from "../src/core/sdk-v1.json";

test("SDK v1 keeps every export package apps were built against", () => {
  for (const [name, exports] of Object.entries(pinned as Record<string, string[]>)) {
    const module = (SDK_MODULES as Record<string, Record<string, unknown>>)[name];
    assert.ok(module, `SDK module ${name}`);
    for (const key of exports) assert.ok(key in module, `${name}.${key} is part of SDK v1`);
  }
});
