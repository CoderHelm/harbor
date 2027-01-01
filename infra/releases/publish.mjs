/**
 * Puts a release's template where CloudFormation can fetch it. GitHub runs it (.github/workflows/install-page.yml),
 * after infra/fetch-release.sh has checked the signature.
 *
 *   node infra/releases/publish.mjs --dist dist
 *
 * What is there already is never replaced. Run again, it goes on where it stopped.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { aws } from "../../installer/lib/aws.mjs";
import { sha256 } from "../build.mjs";
import { sayer } from "../lib/quiet.mjs";
import { ADDRESS, BUCKET, FILES, REGION, VERSION } from "../lib/releases.mjs";

const newer = (a, b) => {
  const [x, y] = [a, b].map((v) => v.slice(1).split(".").map(Number));
  return (x[0] - y[0] || x[1] - y[1] || x[2] - y[2]) > 0;
};

export async function publish({ dist }, io) {
  const read = (name) => io.read(join(dist, name));
  const { version, sha256: said } = JSON.parse(read("latest.json"));
  if (!VERSION.test(version)) throw new Error(`${version} is not a version like v1.2.3.`);
  if (sha256(read("harbor.json")) !== said) throw new Error("harbor.json is not the template latest.json names. Nothing was published.");

  const put = (key, body, rest) => io.aws(["s3api", "put-object", "--bucket", BUCKET, "--key", key, "--body", body, "--content-type", key.endsWith(".json") ? "application/json" : "text/plain", ...rest], { region: REGION });
  for (const name of FILES) {
    const key = `${version}/${name}`;
    await put(key, join(dist, name), ["--if-none-match", "*", "--cache-control", "public, max-age=31536000, immutable"])
      .catch((e) => { if (!/PreconditionFailed|\(412\)/.test(e.message)) throw e; });
    // As a visitor gets it, without signing in.
    if (sha256(await io.fetch(`${ADDRESS}/${key}`)) !== sha256(read(name))) throw new Error(`${key} is there and is not the file of this release. The newest release stays what it was.`);
  }

  const now = await io.fetch(`${ADDRESS}/latest.json`).then((b) => JSON.parse(b).version, () => undefined);
  if (VERSION.test(now) && !newer(version, now)) { io.say(`${version} is there. The newest release stays ${now}.`); return; }
  await put("latest.json", join(dist, "latest.json"), ["--cache-control", "public, max-age=60"]);
  io.say(`${version} is there, and is the newest release.`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({ options: { dist: { type: "string", default: "dist" } } });
  const said = sayer([]);
  const fetchBytes = async (url) => {
    const reply = await fetch(url, { cache: "no-store", signal: AbortSignal.timeout(60_000) });
    if (!reply.ok) throw new Error(`${url} answered with ${reply.status}.`);
    return Buffer.from(await reply.arrayBuffer());
  };
  publish(values, { aws, read: readFileSync, fetch: fetchBytes, say: said(console.log) }).catch((e) => { said(console.error)(e.message); process.exitCode = 1; });
}
