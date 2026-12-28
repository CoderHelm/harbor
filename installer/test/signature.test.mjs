import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createPublicKey } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { AUTHORITY, signedByRelease } from "../lib/signature.mjs";

const RELEASES = "https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/tags/", GITHUB = "https://token.actions.githubusercontent.com";

test("the installer and the updater trust the same authority", () => {
  const updater = readFileSync(new URL("../../infra/functions/updater.py", import.meta.url), "utf8");
  const [, a, b] = updater.match(/AUTHORITY = bytes\.fromhex\(\s*"([0-9a-f]+)"\s*"([0-9a-f]+)"\)/);
  assert.equal(createPublicKey(AUTHORITY).export({ type: "spki", format: "der" }).subarray(-97).toString("hex"), a + b);
});

test("only the release workflow, on the tag of that release, can sign one", () => {
  const dir = mkdtempSync(join(tmpdir(), "harbor-sign-"));
  try {
    const sums = Buffer.from("0000  harbor.json\n");
    writeFileSync(join(dir, "sums"), sums);
    const sign = (workflow, told = GITHUB) => {
      execFileSync(fileURLToPath(new URL("../../infra/test/sign.sh", import.meta.url)), [dir, "sums", workflow, told], { stdio: "pipe" });
      return readFileSync(join(dir, "sums.sigstore.json"));
    };
    const good = sign(`${RELEASES}v1.2.3`), authority = readFileSync(join(dir, "authority.pub"), "utf8");
    const holds = (bundle, { of = sums, version = "v1.2.3", by = authority } = {}) => signedByRelease(of, bundle, version, by);
    assert.ok(holds(good));
    assert.ok(!holds(good, { version: "v1.2.4" }), "another version");
    assert.ok(!holds(good, { of: Buffer.from("1111  harbor.json\n") }), "other files");
    assert.ok(!signedByRelease(sums, good, "v1.2.3"), "another authority");
    assert.ok(!holds(sign("https://github.com/CoderHelm/harbor/.github/workflows/ci.yml@refs/tags/v1.2.3")), "another workflow");
    assert.ok(!holds(sign("https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/heads/v1.2.3")), "a branch");
    assert.ok(!holds(sign("https://github.com/someone/harbor/.github/workflows/release.yml@refs/tags/v1.2.3")), "another repository");
    assert.ok(!holds(sign(`${RELEASES}v1.2.3`, "https://example.com")), "told by somebody else");
    for (const nothing of ["", "{}", "null", '{"verificationMaterial":{"certificate":{"rawBytes":"AAAA"}},"messageSignature":{"signature":""}}']) assert.ok(!holds(nothing));
  } finally {
    rmSync(dir, { recursive: true });
  }
});
