import { verify, X509Certificate } from "node:crypto";

// Who may sign a release: this workflow, on the tag of that release. The updater function checks the same, see infra/functions/updater.py.
const SIGNER = "https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/tags/";
// "sigstore-intermediate" from trusted_root.json in github.com/sigstore/root-signing. It is good until October 2031.
export const AUTHORITY = `-----BEGIN CERTIFICATE-----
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
-----END CERTIFICATE-----`;
// The certificate's extension 1.3.6.1.4.1.57264.1.8: who told Sigstore about the workflow.
const TOLD_BY = "https://token.actions.githubusercontent.com";
const told = Buffer.concat([Buffer.from("060a2b0601040183bf300108", "hex"), Buffer.from([4, TOLD_BY.length + 2, 12, TOLD_BY.length]), Buffer.from(TOLD_BY)]);

// Extension 2.5.29.19 with anything but an empty list. OpenSSL alone lets an odd authority pass for none.
const AN_AUTHORITY = /0603551d13(?!(0101ff)?04023000)/;

/** Whether Harbor's release workflow signed this list of files for this version. What cannot be read was not signed. */
export function signedByRelease(sums, bundle, version, authority = AUTHORITY) {
  try {
    const { verificationMaterial, messageSignature } = JSON.parse(bundle);
    const by = new X509Certificate(authority), leaf = new X509Certificate(Buffer.from(verificationMaterial.certificate.rawBytes, "base64"));
    const { namedCurve } = leaf.publicKey.asymmetricKeyDetails;
    return by.ca && leaf.checkIssued(by) && leaf.verify(by.publicKey)
      // A certificate for signing code, and no authority of its own.
      && !leaf.ca && !AN_AUTHORITY.test(leaf.raw.toString("hex")) && leaf.keyUsage?.join() === "1.3.6.1.5.5.7.3.3" && namedCurve === "prime256v1"
      && leaf.subjectAltName === `URI:${SIGNER}${version}` && leaf.raw.includes(told)
      && verify("sha256", sums, leaf.publicKey, Buffer.from(messageSignature.signature, "base64"));
  } catch {
    return false;
  }
}
