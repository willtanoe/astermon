import test from "node:test";
import assert from "node:assert/strict";
import { buildNodeInstallCommand, isSemverNewer } from "../src/apps/fleet/index";

test("buildNodeInstallCommand uses window.location.origin, root/sudo fallback, and both arch tarballs", () => {
  const prevWindow = (globalThis as { window?: unknown }).window;
  (globalThis as { window?: { location: { origin: string } } }).window = {
    location: { origin: "http://10.252.244.42:8270" },
  };
  try {
    const res = buildNodeInstallCommand({ version: "v0.10.0" });
    assert.equal(res.kind, "release");
    if (res.kind !== "release") return;

    assert.equal(res.version, "0.10.0");
    assert.ok(res.command.includes('--hub-url "http://10.252.244.42:8270"'));
    assert.ok(!/<[A-Z0-9_]+>/.test(res.command), "command must not contain angle-bracket placeholders");
    assert.ok(res.command.includes('read -rsp "Enrollment token: " tok'));
    assert.ok(res.command.includes('ver="0.10.0"'));
    assert.ok(res.command.includes('pkg="astermon-node-${ver}-linux-${arch}.tar.gz"'));
    assert.ok(res.command.includes("https://github.com/willtanoe/astermon/releases/download/v${ver}"));
    assert.ok(res.command.includes("SHA256SUMS"));
    assert.ok(res.command.includes("sha256sum --check --ignore-missing --strict SHA256SUMS"));
    assert.ok(res.command.includes('--wildcards "*/install-node.sh"'));
    assert.ok(res.command.includes('--tarball "$tmp/${pkg}" --sha256 "$pkg_sha" --token-stdin'));
    assert.ok(res.command.includes('if [ "$(id -u)" -eq 0 ]'));
    assert.ok(res.command.includes("command -v sudo"));
    assert.ok(res.command.includes("Root privileges or sudo are required"));

    for (const arch of ["x86_64", "aarch64"]) {
      const resolvedPkg = `astermon-node-${res.version}-linux-${arch}.tar.gz`;
      assert.equal(resolvedPkg, `astermon-node-0.10.0-linux-${arch}.tar.gz`);
    }

    const withToken = buildNodeInstallCommand({
      version: "0.10.0",
      token: "enr_sample_tok",
      hubFingerprint: "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    });
    assert.equal(withToken.kind, "release");
    if (withToken.kind === "release") {
      assert.ok(withToken.command.includes("printf '%s\\n' 'enr_sample_tok'"));
      assert.ok(
        withToken.command.includes(
          "--hub-fingerprint 'sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'",
        ),
      );
      assert.ok(!withToken.command.includes("read -rsp"));
    }
  } finally {
    (globalThis as { window?: unknown }).window = prevWindow;
  }
});

test("buildNodeInstallCommand explains why non-release versions omit the install command", () => {
  for (const [input, expectedVer] of [
    ["0.10.1-rc1", "0.10.1-rc1"],
    ["dev", "dev"],
    ["", "unknown"],
  ] as const) {
    const res = buildNodeInstallCommand({ version: input });
    assert.equal(res.kind, "non_release");
    if (res.kind !== "non_release") continue;
    assert.equal(res.reportedVersion, expectedVer);
    assert.ok(res.message.includes(expectedVer));
    assert.ok(res.message.includes("exact X.Y.Z release versions"));
  }
});

test("isSemverNewer compares X.Y.Z and -rcN strictly", () => {
  assert.equal(isSemverNewer("0.10.1", "0.10.0"), true);
  assert.equal(isSemverNewer("0.10.1-rc2", "0.10.1-rc1"), true);
  assert.equal(isSemverNewer("0.10.1", "0.10.1-rc1"), true);
  assert.equal(isSemverNewer("0.10.0", "0.10.0"), false);
  assert.equal(isSemverNewer("0.9.9", "0.10.0"), false);
  assert.equal(isSemverNewer("0.10.0-rc1", "0.10.0"), false);
});
