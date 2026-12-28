import { createPublicKey, verify, X509Certificate } from "node:crypto";

// Who may sign a release: this workflow, on the tag of that release. The updater function checks the same, see infra/functions/updater.py.
const SIGNER = "https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/tags/";
// "sigstore-intermediate" from trusted_root.json in github.com/sigstore/root-signing. It is good until October 2031.
export const AUTHORITY = `-----BEGIN PUBLIC KEY-----
MHYwEAYHKoZIzj0CAQYFK4EEACIDYgAE8RVS/ysH+NOvuDZyPIZtilgUF9NlarYp
Ad9HP1vBBH1U5CV77LSS7s0ZiH4nE7Hv7ptS6LvvR/STk798LVgMzLlJ4HeIfF3t
HSaexLcYpSASr1kS0N/RgBJz/9jWCiXn
-----END PUBLIC KEY-----`;
// The certificate's extension 1.3.6.1.4.1.57264.1.8: who told Sigstore about the workflow.
const TOLD_BY = "https://token.actions.githubusercontent.com";
const told = Buffer.concat([Buffer.from("060a2b0601040183bf300108", "hex"), Buffer.from([4, TOLD_BY.length + 2, 12, TOLD_BY.length]), Buffer.from(TOLD_BY)]);

/** Whether Harbor's release workflow signed this list of files for this version. */
export function signedByRelease(sums, bundle, version, authority = AUTHORITY) {
  try {
    const { verificationMaterial, messageSignature } = JSON.parse(bundle);
    const leaf = new X509Certificate(Buffer.from(verificationMaterial.certificate.rawBytes, "base64"));
    return leaf.verify(createPublicKey(authority))
      && leaf.subjectAltName === `URI:${SIGNER}${version}`
      && leaf.raw.includes(told)
      && verify("sha256", sums, leaf.publicKey, Buffer.from(messageSignature.signature, "base64"));
  } catch {
    return false;
  }
}
