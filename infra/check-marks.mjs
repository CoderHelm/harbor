// Shows on a real bucket that of two that cross, one always sees the other. The program relies on this to never take a
// payment that somebody has stopped: whoever asks writes "asking" and then reads "stopped", and whoever stops writes
// "stopped" and then lists "asking".
//
//   eval "$(aws configure export-credentials --format env)"
//   node infra/check-marks.mjs --bucket <files bucket> --region us-east-1 --pairs 2000 --at-once 100
//
// It writes only under payments/check/, which nothing reads and which the bucket empties after 15 days.
import { createHash, createHmac, randomUUID } from "node:crypto";
import { parseArgs } from "node:util";

const { values: given } = parseArgs({
  options: { bucket: { type: "string" }, region: { type: "string" }, pairs: { type: "string", default: "2000" }, "at-once": { type: "string", default: "100" }, endpoint: { type: "string" } },
});
const [pairs, atOnce] = [Number(given.pairs), Number(given["at-once"])];
const { AWS_ACCESS_KEY_ID: id, AWS_SECRET_ACCESS_KEY: secret, AWS_SESSION_TOKEN: token } = process.env;
if (!given.bucket || !given.region || !id || !secret || !(pairs > 0) || !(atOnce > 0)) {
  console.error("Say --bucket and --region, and have AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY set.");
  process.exit(2);
}
const base = new URL(given.endpoint ?? `https://${given.bucket}.s3.${given.region}.amazonaws.com`);
const sha = (text) => createHash("sha256").update(text).digest("hex");
const mac = (key, text) => createHmac("sha256", key).update(text).digest();

async function s3(method, path, query = {}) {
  const at = new Date().toISOString().replace(/[-:]|\.\d+/g, "");
  const scope = `${at.slice(0, 8)}/${given.region}/s3/aws4_request`;
  const search = Object.keys(query).sort().map((k) => `${encodeURIComponent(k)}=${encodeURIComponent(query[k])}`).join("&");
  const headers = { host: base.host, "x-amz-content-sha256": sha(""), "x-amz-date": at, ...(token && { "x-amz-security-token": token }) };
  const names = Object.keys(headers).sort();
  const whole = [method, `/${path}`, search, ...names.map((n) => `${n}:${headers[n]}`), "", names.join(";"), sha("")].join("\n");
  const key = [...scope.split("/")].reduce((k, part) => mac(k, part), `AWS4${secret}`);
  const signature = mac(key, ["AWS4-HMAC-SHA256", at, scope, sha(whole)].join("\n")).toString("hex");
  const { host, ...sent } = headers;
  return fetch(`${base.origin}/${path}${search && `?${search}`}`, {
    method,
    headers: { ...sent, authorization: `AWS4-HMAC-SHA256 Credential=${id}/${scope}, SignedHeaders=${names.join(";")}, Signature=${signature}` },
    signal: AbortSignal.timeout(30_000),
  });
}

async function put(path) {
  const r = await s3("PUT", path);
  await r.arrayBuffer();
  if (!r.ok) throw new Error(`writing was answered ${r.status}`);
}

async function isThere(path) {
  const r = await s3("GET", path);
  await r.arrayBuffer();
  if (r.status !== 200 && r.status !== 404) throw new Error(`reading was answered ${r.status}`);
  return r.status === 200;
}

async function holdsSomething(prefix) {
  const r = await s3("GET", "", { "list-type": "2", prefix });
  const text = await r.text();
  if (!r.ok) throw new Error(`listing was answered ${r.status}`);
  return text.includes("<Key>");
}

const run = `payments/check/${randomUUID()}`;
// The two begin up to this many milliseconds apart, in either order, so that their steps cross in every way.
const APART = 60;
const count = { "both saw the other": 0, "only the one who asks saw it": 0, "only the one who stops saw it": 0, "both missed each other": 0, failed: 0 };

async function pair(n) {
  const [asking, stopped] = [`${run}/asking/${n}/`, `${run}/stopped/${n}`];
  const later = () => new Promise((done) => setTimeout(done, Math.random() * APART));
  const asks = async () => (await later(), await put(`${asking}${randomUUID()}`), isThere(stopped));
  const stops = async () => (await later(), await put(stopped), holdsSomething(asking));
  const [a, b] = await Promise.allSettled([asks(), stops()]);
  const why = a.reason ?? b.reason;
  if (why) {
    if (count.failed++ === 0) console.error(`A pair could not be tried: ${why.message}`);
  } else {
    const [saw, seen] = [a.value, b.value];
    count[saw && seen ? "both saw the other" : saw ? "only the one who asks saw it" : seen ? "only the one who stops saw it" : "both missed each other"]++;
  }
}

let next = 0;
await Promise.all(Array.from({ length: Math.min(atOnce, pairs) }, async () => {
  while (next < pairs) await pair(next++);
}));
for (const [what, n] of Object.entries(count)) console.log(`${String(n).padStart(7)}  ${what}`);
const fine = count["both missed each other"] === 0 && count.failed === 0;
console.log(fine ? "The order holds." : count.failed ? "Not every pair was tried, so this proves nothing." : "The order does not hold. Connect no payment provider.");
process.exit(fine ? 0 : 1);
