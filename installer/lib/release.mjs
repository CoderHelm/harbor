import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { signedByRelease, signedOn } from "./signature.mjs";

const RELEASES = "https://github.com/CoderHelm/harbor/releases";
const VERSION = /^v[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}$/;
/** The most bytes each file may have. The updater of an install takes no more either. */
const MOST = { "latest.json": 20_000, "harbor.json": 900_000, SHA256SUMS: 20_000, "SHA256SUMS.sigstore.json": 100_000 };
/** The release this installer came with. A release is only built when this is its number. */
const OWN = `v${JSON.parse(readFileSync(new URL("../../package.json", import.meta.url), "utf8")).version}`;
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const older = (a, b) => {
  const [x, y] = [a, b].map((v) => v.slice(1).split(".").map(Number));
  return (x[0] - y[0] || x[1] - y[1] || x[2] - y[2]) < 0;
};

/** A file of a release, whole within `seconds` and never larger than it may be. */
export async function get(url, fetcher = fetch, seconds = 60) {
  const most = MOST[url.split("/").at(-1)], signal = AbortSignal.timeout(seconds * 1000);
  try {
    let reply;
    for (let to = url, left = 5; ; left--) {
      reply = await fetcher(to, { redirect: "manual", signal });
      if (![301, 302, 303, 307, 308].includes(reply.status)) break;
      to = new URL(reply.headers.get("location"), to).href;
      if (!left || !to.startsWith("https://")) throw new Error(`GitHub sent the installer to ${to}, and it didn't follow. Nothing was changed.`);
    }
    if (reply.status === 404) throw new Error("There is no such release of Harbor. See https://github.com/CoderHelm/harbor/releases");
    if (!reply.ok) throw new Error(`GitHub answered ${reply.status} for ${url}. Try again in a minute.`);
    const parts = [];
    let size = 0;
    for await (const part of reply.body) {
      size += part.length;
      if (size > most) throw new Error(`${url} is larger than it should be. Nothing was changed.`);
      parts.push(part);
    }
    return Buffer.concat(parts);
  } catch (error) {
    throw signal.aborted ? new Error(`GitHub took too long to send ${url}. Try again in a minute.`) : error;
  }
}

/** The template of a release, checked against the list of files that its workflow signed. `own` is the release of this installer. */
export async function fetchRelease(version, { fetcher = fetch, signed = signedByRelease, own = OWN } = {}) {
  const newest = version === "latest" && await get(`${RELEASES}/latest/download/latest.json`, fetcher);
  // Until the signature was checked, this is only the place to look.
  if (newest) ({ version } = JSON.parse(newest));
  if (!VERSION.test(version)) throw new Error(newest ? "The newest release could not be read." : `"${version}" is not a release such as v1.2.3.`);
  const [template, sums, bundle] = await Promise.all(["harbor.json", "SHA256SUMS", "SHA256SUMS.sigstore.json"].map((f) => get(`${RELEASES}/download/${version}/${f}`, fetcher)));
  if (!signed(sums, bundle, version)) throw new Error(`The signature of ${version} is not the one of Harbor's releases. Nothing was changed. If you didn't just download this installer, get the newest one: https://harborforclubs.com/install/`);
  const files = Object.fromEntries(sums.toString().split("\n").map((l) => [l.slice(66), l.slice(0, 64)]));
  if (newest && files["latest.json"] !== sha256(newest)) throw new Error(`The list of releases isn't the one that was signed with ${version}. Nothing was changed.`);
  if (files["harbor.json"] !== sha256(template)) throw new Error(`The template of ${version} is not the one that was released. Nothing was changed.`);
  // An old release is signed as well, and whoever is shown it as the newest should not take it without knowing.
  if (newest && older(version, own)) throw new Error(`GitHub shows ${version} as the newest release, but this installer came with ${own}. Nothing was changed. If ${own} only just came out, try again in an hour. To install ${version} anyway, add --version ${version}.`);
  return { version, template, signed: signedOn(bundle) };
}
