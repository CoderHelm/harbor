import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash, X509Certificate } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { AUTHORITIES, signedByRelease, signerOf } from "../lib/signature.mjs";

const RELEASES = "https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/tags/", GITHUB = "https://token.actions.githubusercontent.com";

test("the installer and the updater trust the same authorities", () => {
  const updater = readFileSync(new URL("../../infra/functions/updater.py", import.meta.url), "utf8");
  const [, list] = updater.match(/^AUTHORITIES = \[([^\]]+)\]$/m);
  const theirs = [...list.matchAll(/bytes\.fromhex\(\s*"([0-9a-f]+)"\s*"([0-9a-f]+)"\)/g)].map(([, a, b]) => a + b);
  const ours = AUTHORITIES.map((pem) => new X509Certificate(pem));
  assert.ok(ours.length && ours.every((a) => a.ca), "they may sign certificates");
  assert.deepEqual(ours.map((a) => a.publicKey.export({ type: "spki", format: "der" }).subarray(-97).toString("hex")), theirs);
});

test("only the release workflow, on the tag of that release, can sign one", () => {
  const dir = mkdtempSync(join(tmpdir(), "harbor-sign-"));
  try {
    const sums = Buffer.from("0000  harbor.json\n");
    writeFileSync(join(dir, "sums"), sums);
    const sign = (workflow, told = GITHUB, uses) => {
      execFileSync(fileURLToPath(new URL("../../infra/test/sign.sh", import.meta.url)), [dir, "sums", workflow, told, ...(uses ? [uses] : [])], { stdio: "pipe" });
      return readFileSync(join(dir, "sums.sigstore.json"));
    };
    const good = sign(`${RELEASES}v1.2.3`), authority = readFileSync(join(dir, "authority.pem"), "utf8");
    const holds = (bundle, { of = sums, version = "v1.2.3", by = authority } = {}) => signedByRelease(of, bundle, version, [by]);
    assert.ok(holds(good));
    assert.ok(!holds(good, { version: "v1.2.4" }), "another version");
    assert.ok(!holds(good, { of: Buffer.from("1111  harbor.json\n") }), "other files");
    assert.ok(!signedByRelease(sums, good, "v1.2.3"), "another authority");
    // Named as the updater looks for it: the hash of the key as it stands there.
    const key = new X509Certificate(authority).publicKey.export({ type: "spki", format: "der" }).subarray(-97);
    assert.equal(signerOf(sums, good, "v1.2.3", [...AUTHORITIES, authority]), createHash("sha256").update(key).digest("hex"));
    assert.equal(signerOf(sums, good, "v1.2.4", [...AUTHORITIES, authority]), undefined);
    assert.ok(!holds(sign("https://github.com/CoderHelm/harbor/.github/workflows/ci.yml@refs/tags/v1.2.3")), "another workflow");
    assert.ok(!holds(sign("https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/heads/v1.2.3")), "a branch");
    assert.ok(!holds(sign("https://github.com/someone/harbor/.github/workflows/release.yml@refs/tags/v1.2.3")), "another repository");
    assert.ok(!holds(sign(`${RELEASES}v1.2.3`, "https://example.com")), "told by somebody else");
    const usual = "keyUsage=critical,digitalSignature", purpose = "extendedKeyUsage=codeSigning";
    assert.ok(holds(sign(`${RELEASES}v1.2.3`, GITHUB, `${usual}\n${purpose}`)));
    assert.ok(!holds(sign(`${RELEASES}v1.2.3`, GITHUB, `${usual}\n${purpose}\nbasicConstraints=critical,CA:TRUE`)), "an authority itself");
    assert.ok(!holds(sign(`${RELEASES}v1.2.3`, GITHUB, usual)), "for no purpose");
    assert.ok(!holds(sign(`${RELEASES}v1.2.3`, GITHUB, `${usual}\nextendedKeyUsage=serverAuth`)), "for another purpose");
    assert.ok(!holds(sign(`${RELEASES}v1.2.3,URI:https://example.com`)), "a second name");
    assert.ok(!holds(sign(`${RELEASES}v1.2.34`)), "a name that only begins with it");
    for (const nothing of ["", "{}", "null", '{"verificationMaterial":{"certificate":{"rawBytes":"AAAA"}},"messageSignature":{"signature":""}}']) assert.ok(!holds(nothing));
  } finally {
    rmSync(dir, { recursive: true });
  }
});
