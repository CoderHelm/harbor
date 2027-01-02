import { createHash, verify, X509Certificate } from "node:crypto";

// Who may sign a release: this workflow, on the tag of that release. The updater function checks the same, see infra/functions/updater.py.
const SOURCE = "https://github.com/CoderHelm/harbor";
const SIGNER = `${SOURCE}/.github/workflows/release.yml@refs/tags/`;
// What GitHub calls the repository for itself. It stays, also when somebody else takes over the name.
const REPOSITORY = "1506397005";
// "sigstore-intermediate" from trusted_root.json in github.com/sigstore/root-signing. It is good until October 2031.
// Before it changes, a release adds the new one here. See infra/releases/README.md.
export const AUTHORITIES = [`-----BEGIN CERTIFICATE-----
MIICGjCCAaGgAwIBAgIUALnViVfnU0brJasmRkHrn/UnfaQwCgYIKoZIzj0EAwMw
KjEVMBMGA1UEChMMc2lnc3RvcmUuZGV2MREwDwYDVQQDEwhzaWdzdG9yZTAeFw0y
MjA0MTMyMDA2MTVaFw0zMTEwMDUxMzU2NThaMDcxFTATBgNVBAoTDHNpZ3N0b3Jl
LmRldjEeMBwGA1UEAxMVc2lnc3RvcmUtaW50ZXJtZWRpYXRlMHYwEAYHKoZIzj0C
AQYFK4EEACIDYgAE8RVS/ysH+NOvuDZyPIZtilgUF9NlarYpAd9HP1vBBH1U5CV7
7LSS7s0ZiH4nE7Hv7ptS6LvvR/STk798LVgMzLlJ4HeIfF3tHSaexLcYpSASr1kS
0N/RgBJz/9jWCiXno3sweTAOBgNVHQ8BAf8EBAMCAQYwEwYDVR0lBAwwCgYIKwYB
BQUHAwMwEgYDVR0TAQH/BAgwBgEB/wIBADAdBgNVHQ4EFgQU39Ppz1YkEZb5qNjp
KFWixi4YZD8wHwYDVR0jBBgwFoAUWMAeX5FFpWapesyQoZMi0CrFxfowCgYIKoZI
zj0EAwMDZwAwZAIwPCsQK4DYiZYDPIaDi5HFKnfxXx6ASSVmERfsynYBiX2X6SJR
nZU84/9DZdnFvvxmAjBOt6QpBlc4J/0DxvkTCqpclvziL6BCCPnjdlIB3Pu3BxsP
mygUY7Ii2zbdCdliiow=
-----END CERTIFICATE-----`];
const TOLD_BY = "https://token.actions.githubusercontent.com";

const hex = (bytes) => Buffer.from(bytes).toString("hex"), size = (bytes) => bytes.length.toString(16).padStart(2, "0");
const string = (text) => `0c${size(text)}${hex(text)}`;
/** What Sigstore writes down about a run, by the last number: github.com/sigstore/fulcio, docs/oid-info.md. */
const about = (what, text) => [`060a2b0601040183bf3001${what.toString(16).padStart(2, "0")}`, `04${size(`..${text}`)}${string(text)}`];

/**
 * Node reads a certificate loosely and doesn't show all of it. So some parts are looked for as the bytes they
 * have to be: the start of each once and no more, whether it is the part itself or a copy inside another one, with its value right behind it.
 */
const parts = (version) => [
  about(8, TOLD_BY), about(12, SOURCE), about(14, `refs/tags/${version}`), about(15, REPOSITORY), about(20, "push"),
  // For signatures only, the key on P-256 and written out.
  ["0603551d0f", "0101ff040403020780"], ["301306072a8648ce3d020106082a8648ce3d030107", "03420004"],
];
const once = (all, [start, value]) => all.split(start).length === 2 && all.includes(start + value);
// Extension 2.5.29.19 with anything but an empty list. OpenSSL alone lets an odd authority pass for none.
const AN_AUTHORITY = /0603551d13(?!(0101ff)?04023000)/;

/** Bytes from base64 that is written in its one usual form. */
function bytes(text) {
  const found = Buffer.from(text, "base64");
  if (found.toString("base64") !== text) throw new Error("not base64");
  return found;
}

/** What latest.json calls a key: the hash of the key itself. */
const nameOf = (authority) => createHash("sha256").update(new X509Certificate(authority).publicKey.export({ type: "spki", format: "der" }).subarray(-97)).digest("hex");

function holds(sums, bundle, version, authority) {
  try {
    const { verificationMaterial, messageSignature } = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bundle));
    const given = bytes(verificationMaterial.certificate.rawBytes);
    const by = new X509Certificate(authority), leaf = new X509Certificate(given), all = hex(given);
    return by.ca && leaf.checkIssued(by) && leaf.verify(by.publicKey)
      // The certificate and nothing after it, of version 3, and signed over SHA-384, which stands in it twice.
      && leaf.raw.equals(given) && /^3082.{4}3082.{4}a003020102/.test(all) && all.split("300a06082a8648ce3d040303").length === 3
      // For signing code, and no authority of its own.
      && !leaf.ca && !AN_AUTHORITY.test(all) && leaf.keyUsage?.join() === "1.3.6.1.5.5.7.3.3"
      && leaf.subjectAltName === `URI:${SIGNER}${version}` && parts(version).every((part) => once(all, part))
      && verify("sha256", sums, leaf.publicKey, bytes(messageSignature.signature));
  } catch {
    return false;
  }
}

/** The name of the key with which Harbor's release workflow signed this list of files for this version. What cannot be read was not signed. */
export function signerOf(sums, bundle, version, authorities = AUTHORITIES) {
  const by = authorities.find((authority) => holds(sums, bundle, version, authority));
  return by && nameOf(by);
}
/** Whether it did. The build of the next release asks this function of the release before, so its name and what it takes stay. */
export const signedByRelease = (...asked) => signerOf(...asked) !== undefined;

/** The day a release was signed: its certificate begins then, and only lives for ten minutes. */
export const signedOn = (bundle) => new Date(new X509Certificate(Buffer.from(JSON.parse(bundle).verificationMaterial.certificate.rawBytes, "base64")).validFrom);
