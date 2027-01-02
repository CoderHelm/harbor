/**
 * Asks whether the pages people see are the ones in dist, and come with the headers of infra/template.yaml.
 *
 *   node infra/live.mjs [--wait]
 *
 * Ends with 0 when all of it is so, and with 3 when a page or a header is not. With --wait it asks again for five
 * minutes, which is more than CloudFront needs after a deploy.
 */
import { readdirSync, readFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { SITE } from "../config.mjs";
import { HEADERS } from "./headers.mjs";

/** Every file somebody can open, and the address it is at. */
export function pages(folder) {
  return readdirSync(folder, { recursive: true, withFileTypes: true }).filter((f) => f.isFile()).map((f) => {
    const path = relative(folder, join(f.parentPath, f.name)).split(sep).join("/");
    return { file: join(folder, path), address: `/${path.replace(/(^|\/)index\.html$/, "$1")}` };
  }).toSorted((a, b) => a.address.localeCompare(b.address));
}

export async function different(base, folder, get) {
  const all = pages(folder), wrong = [];
  if (!all.length) throw new Error(`There is nothing in ${folder}. Build the site first.`);
  // A few at a time. Nobody's page should be slow because of this.
  await Promise.all(Array.from({ length: 8 }, async (_, lane) => {
    for (let i = lane; i < all.length; i += 8) {
      const there = await get(`${base}${all[i].address}`);
      if (!there || !readFileSync(all[i].file).equals(there)) wrong.push(all[i].address);
    }
  }));
  return { looked: all.length, wrong: wrong.toSorted() };
}

/** A sentence for each header that is not what the template says. `sent` are the headers of an answer, or nothing when there was none. */
export const otherHeaders = (sent) => (sent ? Object.entries(HEADERS).filter(([name, value]) => sent.get(name) !== value).map(([name, value]) => `The header ${name} is not the one in site/infra/template.yaml.\n  people get: ${sent.get(name) ?? "nothing"}\n  it should be: ${value}`)
  : ["The front page did not answer, so nobody knows its headers."]);

const get = (url) => fetch(url, { redirect: "manual", headers: { "cache-control": "no-cache" }, signal: AbortSignal.timeout(20_000) })
  .then(async (r) => (r.status === 200 ? Buffer.from(await r.arrayBuffer()) : undefined)).catch(() => undefined);
const sent = () => fetch(SITE, { redirect: "manual", signal: AbortSignal.timeout(20_000) }).then((r) => (r.status === 200 ? r.headers : undefined)).catch(() => undefined);

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const folder = fileURLToPath(new URL("../dist", import.meta.url));
  let found, headers;
  for (let tries = process.argv.includes("--wait") ? 20 : 1; tries > 0; tries--) {
    found = await different(SITE, folder, get);
    headers = otherHeaders(await sent());
    if ((!found.wrong.length && !headers.length) || tries === 1) break;
    await new Promise((r) => setTimeout(r, 15_000));
  }
  console.log(found.wrong.length ? `${found.wrong.length} of ${found.looked} are not the new ones:\n${found.wrong.slice(0, 20).join("\n")}` : `All ${found.looked} are the new ones.`);
  console.log(headers.length ? headers.join("\n") : "Every header is the one in the template.");
  process.exitCode = found.wrong.length || headers.length ? 3 : 0;
}
