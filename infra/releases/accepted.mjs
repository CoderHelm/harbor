/**
 * Stops a release that running installs would refuse. Its signature is there already, and nobody has seen it yet.
 *
 *   node infra/releases/accepted.mjs --dist dist --last last
 *
 * Asks the installer and the updater of this release, and those of the release before, as they were built. The one before
 * has to know the key of this one: every install that is older goes through it, and would be left behind otherwise.
 * `last` is the folder infra/releases/last.sh filled. It is empty for the first release.
 */
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const UPDATER = `
import json, sys, types
sys.modules["boto3"] = types.SimpleNamespace(client=lambda *_, **__: None)
code, sums, bundle, version = json.load(sys.stdin)
updater = {"__name__": "updater"}
exec(compile(code, "updater.py", "exec"), updater)
print(updater["signed_by_release"](sums.encode(), bundle.encode(), version))
`;

/** Which programs in the folder `by` refuse the release in the folder `dist`. */
export async function refusing(by, dist) {
  const read = (from, name) => readFileSync(join(from, name), "utf8"), json = (from, name) => JSON.parse(read(from, name));
  const version = json(dist, "latest.json").version, asked = [read(dist, "SHA256SUMS"), read(dist, "SHA256SUMS.sigstore.json"), version];
  const theirs = json(by, "latest.json").version, no = [], work = mkdtempSync(join(tmpdir(), "harbor-accepted-"));
  try {
    execFileSync("tar", ["-xzf", resolve(by, "harbor-install.tgz"), "-C", work]);
    const { signedByRelease } = await import(pathToFileURL(join(work, "package/installer/lib/signature.mjs")).href);
    if (signedByRelease(...asked.slice(0, 2).map((text) => Buffer.from(text)), version) !== true) no.push(`the installer of ${theirs}`);
    const code = json(by, "harbor.json").Resources.Updater.Properties.Code.ZipFile;
    if (execFileSync("python3", ["-I", "-c", UPDATER], { input: JSON.stringify([code, ...asked]), encoding: "utf8" }).trim() !== "True") no.push(`the updater of ${theirs}`);
  } finally {
    rmSync(work, { recursive: true });
  }
  return no;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values: { dist, last } } = parseArgs({ options: { dist: { type: "string" }, last: { type: "string" } } });
  const before = existsSync(join(last, "latest.json"));
  const no = [...await refusing(dist, dist), ...(before ? await refusing(last, dist) : [])];
  if (no.length) throw new Error(`The signature of this release is refused by ${no.join(" and ")}. Nothing was published. See "When Sigstore changes its key" in infra/releases/README.md.`);
  console.log(before ? "This release and the one before accept the signature." : "This release accepts its signature. It is the first one.");
}
