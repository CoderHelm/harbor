import { createHash } from "node:crypto";
import { signedByRelease } from "./signature.mjs";

const RELEASES = "https://github.com/CoderHelm/harbor/releases";
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

async function get(url, fetcher) {
  const reply = await fetcher(url, { redirect: "follow" });
  if (reply.status === 404) throw new Error("There is no such release of Harbor. See https://github.com/CoderHelm/harbor/releases");
  if (!reply.ok) throw new Error(`GitHub answered ${reply.status} for ${url}. Try again in a minute.`);
  return Buffer.from(await reply.arrayBuffer());
}

/** The template of a release, checked against the sums that its workflow signed. */
export async function fetchRelease(version, fetcher = fetch, signed = signedByRelease) {
  if (version !== "latest" && !/^v\d+\.\d+\.\d+$/.test(version)) throw new Error(`"${version}" is not a release such as v1.2.3.`);
  if (version === "latest") {
    ({ version } = JSON.parse(await get(`${RELEASES}/latest/download/latest.json`, fetcher)));
    if (!/^v\d+\.\d+\.\d+$/.test(version)) throw new Error("The newest release could not be read.");
  }
  const [template, sums, bundle] = await Promise.all(["harbor.json", "SHA256SUMS", "SHA256SUMS.sigstore.json"].map((f) => get(`${RELEASES}/download/${version}/${f}`, fetcher)));
  if (!signed(sums, bundle, version)) throw new Error(`The signature of ${version} is not the one of Harbor's releases. Nothing was changed.`);
  const wanted = sums.toString().split("\n").find((l) => l.endsWith("  harbor.json"))?.slice(0, 64);
  if (!wanted || wanted !== sha256(template)) throw new Error(`The template of ${version} is not the one that was released. Nothing was changed.`);
  return { version, template };
}
