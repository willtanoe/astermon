import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import Ajv from "ajv";

const ROOT = path.resolve(process.cwd(), "..", "schemas");

function readJson(filePath: string): unknown {
  return JSON.parse(fs.readFileSync(filePath, "utf8"));
}

function collectTargets(): Array<[string, string]> {
  const targets: Array<[string, string]> = [
    ["envelope", path.join(ROOT, "envelope.json")],
    ["result", path.join(ROOT, "result.json")],
    ["events", path.join(ROOT, "events.json")],
  ];
  const toolFiles = fs
    .readdirSync(path.join(ROOT, "tools"))
    .filter((f) => f.endsWith(".json"))
    .sort();
  for (const file of toolFiles) {
    targets.push([`tools.${file.slice(0, -5)}`, path.join(ROOT, "tools", file)]);
  }
  return targets;
}

function fixtureNames(dir: string): string[] {
  return fs
    .readdirSync(dir)
    .filter((f) => f.endsWith(".json"))
    .map((f) => f.slice(0, -5))
    .sort();
}

test("S3: shared JSON schemas and fixtures agree in TypeScript", () => {
  const ajv = new Ajv({ allErrors: true, strict: false });
  const targets = collectTargets();
  assert.equal(targets.length, 20, "expected 3 core schemas + 17 v1 tool schemas");

  const expected = targets.map(([name]) => name).sort();
  assert.deepEqual(fixtureNames(path.join(ROOT, "fixtures", "valid")), expected);
  assert.deepEqual(fixtureNames(path.join(ROOT, "fixtures", "invalid")), expected);

  for (const [name, schemaPath] of targets) {
    const schema = readJson(schemaPath) as Record<string, unknown>;
    const validate = ajv.compile(schema);

    const valid = readJson(path.join(ROOT, "fixtures", "valid", `${name}.json`));
    assert.equal(
      validate(valid),
      true,
      `valid fixture ${name} failed in TS: ${ajv.errorsText(validate.errors)}`,
    );

    const invalid = readJson(path.join(ROOT, "fixtures", "invalid", `${name}.json`));
    assert.equal(
      validate(invalid),
      false,
      `invalid fixture ${name} unexpectedly passed in TS`,
    );
  }
});
