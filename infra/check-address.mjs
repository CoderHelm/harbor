/**
 * Asks an installed Harbor which address it counts a caller by, for the limits per address.
 *
 *   node infra/check-address.mjs --host demo.example.com
 *
 * It writes made up addresses wherever a caller can and asks, one address at a time, whether that is the one
 * that was counted. Harbor says only yes or no. Your own address comes from checkip.amazonaws.com, or
 * from --own. The computer must reach the internet from one IPv4 address. Nothing is changed.
 */
import { request } from "node:https";
import { isIPv4 } from "node:net";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

// Set aside for examples, so they are nobody's.
const MADE_UP = ["192.0.2.1", "192.0.2.2"];

export async function check({ host, own }, { get, say }) {
  own ??= (await get("https://checkip.amazonaws.com/", {})).body.trim();
  if (!isIPv4(own)) throw new Error("Your own IPv4 address could not be found. Give it with --own.");
  const counted = [];
  for (const [address, what] of [[own, "your own address"], ...MADE_UP.map((a) => [a, "a made up address"]), ["unknown", "one for everybody"]]) {
    const { status, headers } = await get(`https://${host}/v1/health`, { "x-forwarded-for": MADE_UP.join(", "), "x-harbor-address": MADE_UP[0], "x-harbor-edge-ran": "a guess", "x-harbor-counted-as": address });
    const answer = headers["x-harbor-counted-as"];
    if (status !== 200 || !["yes", "no"].includes(answer)) throw new Error(`https://${host} did not answer the question (${status}). It may run a version from before this check.`);
    say(`${answer.padEnd(4)}${address}, ${what}`);
    if (answer === "yes") counted.push(address);
  }
  if (counted.length === 1 && counted[0] === own) {
    say("Good. Harbor counts the caller's own address, whatever the caller writes.");
    return 0;
  }
  if (counted.some((a) => MADE_UP.includes(a))) say("Bad. A caller can choose the address, so the limits per address stop nobody.");
  else if (counted.includes("unknown")) say("Too strict. Harbor was not told the address by its own function at the edge, so all callers share one limit.");
  else say("Not clear. Harbor counts an address that is none of these. If your network uses several, give the right one with --own.");
  return 1;
}

/** Always over IPv4, so that both sides speak of the same address. */
const get = (url, headers) =>
  new Promise((resolve, reject) => {
    const call = request(url, { headers, family: 4, timeout: 20_000 }, (r) => {
      let body = "";
      r.on("data", (part) => { body += part; }).on("end", () => resolve({ status: r.statusCode, headers: r.headers, body })).on("error", reject);
    });
    call.on("timeout", () => call.destroy(new Error(`${new URL(url).host} did not answer in time.`))).on("error", reject).end();
  });

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({ options: { host: { type: "string" }, own: { type: "string" } } });
  if (!values.host) throw new Error("--host needs the address of the install, such as demo.example.com.");
  check(values, { get, say: console.log }).then((code) => { process.exitCode = code; }, (e) => { console.error(e.message); process.exitCode = 1; });
}
