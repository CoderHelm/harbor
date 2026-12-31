import assert from "node:assert/strict";
import { execFile, execFileSync, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { build, sha256 } from "../build.mjs";
import { deploys } from "../lib/deploys.mjs";
import { ADDRESS, BUCKET, FILES, publisher, releases } from "../lib/releases.mjs";
import { refusing } from "../releases/accepted.mjs";
import { file, written } from "../releases/build.mjs";
import { newer, notes, read, restarts, sameInstaller } from "../releases/notes.mjs";
import { publish } from "../releases/publish.mjs";

const list = (v) => [v].flat();
const text = (v) => (v["Fn::Sub"] ?? v).replace("${AWS::Partition}", "aws");
const like = (pattern, value) => new RegExp(`^${pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replaceAll("*", ".*")}$`, "i").test(value);
const covers = (s, action, on, has) => list(s.Action).some((a) => like(a, action)) && list(s.Resource).some((r) => like(text(r), on)) && Object.entries(s.Condition ?? {}).every(([op, keys]) => Object.entries(keys).every(([key, want]) => {
  if (op === "Null") return String(has[key] === undefined) === want;
  if (op === "Bool") return String(has[key]) === want;
  return assert.fail(op);
}));
const bucketPolicy = releases().Resources.BucketPolicy.Properties.PolicyDocument;
/** What AWS answers inside one account: a refusal in either policy wins, then either may allow it. */
const may = (own, action, on, has = {}) => {
  const all = [...bucketPolicy.Statement, ...own.Statement].filter((s) => covers(s, action, on, { "aws:SecureTransport": true, ...has }));
  return all.some((s) => s.Effect === "Allow") && !all.some((s) => s.Effect === "Deny");
};
const nobody = { Statement: [] }, root = { Statement: [{ Effect: "Allow", Action: "s3:*", Resource: "*" }] };
const at = (key) => `arn:aws:s3:::${BUCKET}${key ? `/${key}` : ""}`;
const once = { "s3:if-none-match": "*" };

test("template.yaml is what the code writes", () => {
  assert.equal(readFileSync(file, "utf8").replaceAll("\r\n", "\n"), written(), "Run node infra/releases/build.mjs. An administrator has to apply the change.");
});

test("the publishing role adds a release and points to it, and can do nothing else", () => {
  assert.ok(may(publisher, "s3:PutObject", at("v1.2.3/harbor.json"), once));
  assert.equal(may(publisher, "s3:PutObject", at("v1.2.3/harbor.json")), false, "a release could be replaced");
  assert.ok(may(publisher, "s3:PutObject", at("latest.json")), "latest.json is the one key written twice");
  for (const key of ["index.html", "latest.json.js", "other/harbor.json"]) assert.equal(may(publisher, "s3:PutObject", at(key), once), false, key);
  for (const action of ["DeleteObject", "DeleteObjectVersion", "PutObjectAcl", "PutObjectTagging"]) for (const key of ["v1.2.3/harbor.json", "latest.json"]) assert.equal(may(publisher, `s3:${action}`, at(key), once), false, `${action} ${key}`);
  for (const action of ["DeleteBucket", "PutBucketPolicy", "DeleteBucketPolicy", "PutBucketVersioning", "PutBucketPublicAccessBlock", "PutLifecycleConfiguration", "PutReplicationConfiguration", "PutBucketOwnershipControls", "PutBucketAcl", "PutBucketCORS", "PutEncryptionConfiguration", "ListBucket"]) {
    assert.equal(may(publisher, `s3:${action}`, at()), false, action);
  }
});

test("only a job in the environment releases can take the role, and it holds that one policy", () => {
  const { Publisher: role } = deploys().Resources;
  assert.deepEqual(role.Properties.Policies.map((p) => p.PolicyDocument), [publisher]);
  assert.equal(role.Properties.ManagedPolicyArns, undefined);
  const [s, ...more] = role.Properties.AssumeRolePolicyDocument.Statement;
  assert.equal(more.length, 0);
  assert.deepEqual(s.Condition.StringEquals["token.actions.githubusercontent.com:sub"], { "Fn::Sub": "repo:${Owner}/${Repository}:environment:releases" });
});

test("anybody reads a file and nobody else writes one, not even without encryption or by an administrator's slip", () => {
  assert.ok(may(nobody, "s3:GetObject", at("v1.2.3/harbor.json")));
  assert.equal(may(nobody, "s3:GetObject", at("v1.2.3/harbor.json"), { "aws:SecureTransport": false }), false);
  assert.equal(may(nobody, "s3:ListBucket", at()), false);
  assert.equal(may(nobody, "s3:PutObject", at("v1.2.3/harbor.json"), once), false);
  for (const action of ["s3:PutObject", "s3:DeleteObject", "s3:DeleteObjectVersion"]) assert.equal(may(root, action, at("v1.2.3/harbor.json")), false, action);
  const { PublicAccessBlockConfiguration: block, VersioningConfiguration: kept } = releases().Resources.Bucket.Properties;
  assert.deepEqual([block.BlockPublicAcls, block.IgnorePublicAcls, kept.Status], [true, true, "Enabled"]);
});

test("CloudFormation can take the template by its address, with room to grow", () => {
  // AWS refuses one over 1 MB, and an install that updates itself one over 900 KB.
  const size = JSON.stringify(build({ version: "v1.2.3", program: "a".repeat(64) })).length;
  assert.ok(size < 800_000, `the template is ${size} bytes`);
});

test("the template holds the hash of the program, and refuses another one", () => {
  const { Release, Migration } = build({ version: "v1.2.3", program: "a".repeat(64) }).Resources;
  assert.deepEqual(Release.Properties.Files, [{ name: "harbor.zip", sha256: "a".repeat(64) }]);
  assert.equal(Migration.Properties.Program, "a".repeat(64));
});

/** S3 as far as it matters here: a key that is there is not written with If-None-Match. */
function made(version, there = {}) {
  const files = { "harbor.json": `template of ${version}`, "SHA256SUMS": "sums", "SHA256SUMS.sigstore.json": "{}" };
  files["latest.json"] = JSON.stringify({ version, sha256: sha256(files["harbor.json"]) });
  const said = [], read = (path) => Buffer.from(files[path.replace("dist/", "")]);
  const io = {
    read, say: (t) => said.push(t),
    aws: async (args) => {
      const arg = (n) => args[args.indexOf(n) + 1];
      if (args.includes("--if-none-match") && there[arg("--key")] !== undefined) throw new Error("An error occurred (PreconditionFailed) when calling the PutObject operation");
      there[arg("--key")] = files[arg("--body").replace("dist/", "")];
    },
    fetch: async (url) => { const found = there[url.replace(`${ADDRESS}/`, "")]; if (found === undefined) throw new Error("404"); return Buffer.from(found); },
  };
  return { files, there, said, go: () => publish({ dist: "dist" }, io) };
}

test("a release goes up whole, and only then is it the newest", async () => {
  const one = made("v1.2.3");
  await one.go();
  assert.deepEqual(Object.keys(one.there), [...FILES.map((f) => `v1.2.3/${f}`), "latest.json"]);
  await one.go();
  assert.match(one.said.at(-1), /stays v1.2.3/);
  await made("v1.10.0", one.there).go();
  assert.equal(JSON.parse(one.there["latest.json"]).version, "v1.10.0");
  await made("v1.9.0", one.there).go();
  assert.equal(JSON.parse(one.there["latest.json"]).version, "v1.10.0", "an older release never becomes the newest");
});

test("a file that is there and is another one stops it", async () => {
  const one = made("v1.2.3", { "v1.2.3/harbor.json": "something else" });
  await assert.rejects(one.go(), /not the file of this release/);
  assert.equal(one.there["latest.json"], undefined);
  const wrong = made("v1.2.3");
  wrong.files["harbor.json"] = "changed";
  await assert.rejects(wrong.go(), /Nothing was published/);
  assert.deepEqual(wrong.there, {});
});

test("a release says when it restarts the database, and only then", () => {
  const now = build({ version: "v1.2.0", program: "0".repeat(64) }), before = build({ version: "v1.1.0", program: "1".repeat(64) });
  const last = { latest: { version: "v1.1.0", restarts: { "v1.0.0": 20 } }, template: before, signer: "a" };
  const say = (text, more = {}) => notes({ version: "v1.2.0", text, template: now, last, ...more });
  assert.deepEqual(say("New things.\n"), { notes: "New things.", restarts: { "v1.0.0": 20 }, minutes: {}, through: { a: "v1.1.0" } });
  assert.throws(() => say("Restarts the database: 10 seconds\n\nNew things."), /does not restart/);
  const changes = [
    (t) => { Object.values(t.Resources).find((r) => r.Type === "AWS::RDS::DBClusterParameterGroup").Properties.Parameters.log_error_verbosity = "default"; },
    (t) => { t.Resources.Database.Properties.EngineVersion = "16.1"; },
    (t) => { t.Resources.DatabaseWriter.Properties.DBInstanceClass = "db.r8g.large"; },
  ];
  for (const change of changes) {
    const template = structuredClone(before);
    change(template);
    assert.throws(() => say("New things.", { last: { ...last, template } }), /so it restarts/);
    assert.deepEqual(say("Restarts the database: 10 seconds\n\nNew things.", { last: { ...last, template } }), { notes: "New things.", restarts: { "v1.0.0": 20, "v1.2.0": 10 }, minutes: {}, through: { a: "v1.1.0" } });
  }
  // The first release has nothing to be compared with, and nobody updates to it.
  assert.deepEqual(say("Restarts the database: 10 seconds\nNew things.", { last: undefined }), { notes: "New things.", restarts: {}, minutes: {}, through: {} });
  assert.throws(() => say("Restarts the database: a little"), /has to read like/);
  assert.throws(() => say("  \n"), /says nothing/);
  assert.throws(() => say("a".repeat(3501)), /longer than/);
  assert.throws(() => say("New.", { last: { ...last, latest: { version: "v1.2.0" } } }), /is not newer/);
  assert.ok(newer("v1.10.0", "v1.9.9") && !newer("v1.9.9", "v1.10.0"));
  assert.ok(restarts(now).length > 100, "the settings are found in the template");
});

test("a release says how long its slow steps take, beside a restart or alone", () => {
  const template = build({ version: "v1.2.0", program: "0".repeat(64) });
  const last = { latest: { version: "v1.1.0", minutes: { "v1.0.0": 12 }, through: { a: "v0.9.0", b: "v1.0.0" } }, template, signer: "b" };
  const through = { a: "v0.9.0", b: "v1.1.0" };
  const say = (text) => notes({ version: "v1.2.0", text, template, last });
  assert.deepEqual(say("Slow steps: 40 minutes\n\nNew things."), { notes: "New things.", restarts: {}, minutes: { "v1.0.0": 12, "v1.2.0": 40 }, through });
  assert.deepEqual(say("New things.\nSlow steps: 40 minutes"), { notes: "New things.\nSlow steps: 40 minutes", restarts: {}, minutes: { "v1.0.0": 12 }, through });
  assert.throws(() => notes({ version: "v1.2.0", text: "New.", template, last: { ...last, signer: undefined } }), /doesn't know the key that v1\.1\.0 was signed with/);
  const both = ["Restarts the database: 10 seconds", "Slow steps: 40 minutes"];
  for (const lines of [both, [...both].reverse()]) assert.deepEqual(read(`${lines.join("\n")}\n\nNew things.`), { seconds: 10, minutes: 40, notes: "New things." });
  assert.throws(() => read("Slow steps: forty minutes\nNew."), /has to read like "Slow steps/);
  assert.throws(() => read("Slow steps: 4 minutes\nSlow steps: 5 minutes\nNew."), /be there once/);
});

test("the steps of a tag that never became a release count in the next one", () => {
  const template = build({ version: "v1.2.5", program: "0".repeat(64) });
  const last = { latest: { version: "v1.2.3", minutes: { "v1.2.0": 5 } }, template, signer: "a" };
  const files = { "v1.2.2": "Slow steps: 90 minutes\nOut long ago.", "v1.2.3": "Slow steps: 80 minutes\nOut.", "v1.2.4": "Slow steps: 40 minutes\nNever out.", "v1.2.5": "Slow steps: 3 minutes\nNew.", "v1.3.0": "Slow steps: 70 minutes\nLater." };
  const say = (texts, more = {}) => notes({ version: "v1.2.5", text: texts["v1.2.5"], template, last: { ...last, ...more }, texts });
  assert.deepEqual(say(files), { notes: "New.", restarts: {}, minutes: { "v1.2.0": 5, "v1.2.4": 40, "v1.2.5": 3 }, through: { a: "v1.2.3" } });
  assert.throws(() => say({ ...files, "v1.2.4": "Slow steps: some\nNever out." }), /has to read like/);
  // A restart that a tag in between measured longer counts too, but not when the settings are what they were.
  const restarts = { ...files, "v1.2.4": "Restarts the database: 60 seconds\nNever out." }, before = structuredClone(template);
  assert.deepEqual(say(restarts).restarts, {});
  before.Resources.Database.Properties.EngineVersion = "16.1";
  assert.deepEqual(say({ ...restarts, "v1.2.5": "Restarts the database: 10 seconds\nNew." }, { template: before }).restarts, { "v1.2.4": 60, "v1.2.5": 10 });
});

test("the build hands every file with notes over", () => {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "harbor-notes-"))), root = new URL("../../", import.meta.url).pathname;
  try {
    for (const part of ["infra", "installer"]) cpSync(join(root, part), join(dir, part), { recursive: true, filter: (from) => !from.includes("node_modules") });
    writeFileSync(join(dir, "package.json"), '{ "type": "module", "version": "1.2.5" }');
    mkdirSync(join(dir, "releases"));
    writeFileSync(join(dir, "releases/v1.2.4.md"), "Slow steps: 40 minutes\nNever out.");
    writeFileSync(join(dir, "releases/v1.2.5.md"), "New.");
    // Without a release that is out nothing is compared, so a stand-in says what the last one was.
    const script = join(dir, "infra/releases/notes.mjs"), own = readFileSync(script, "utf8");
    writeFileSync(script, own.replace("signerOf(of(\"SHA256SUMS\"), of(\"SHA256SUMS.sigstore.json\"), before.latest.version)", '"a"'));
    mkdirSync(join(dir, "last"));
    writeFileSync(join(dir, "last/latest.json"), '{ "version": "v1.2.3" }');
    writeFileSync(join(dir, "last/harbor.json"), JSON.stringify(build({ version: "v1.2.3", program: "0".repeat(64) })));
    execFileSync(process.execPath, [script, "--version", "v1.2.5", "--last", join(dir, "last"), "--out", join(dir, "notes.json")], { stdio: "pipe" });
    assert.deepEqual(JSON.parse(readFileSync(join(dir, "notes.json"), "utf8")).minutes, { "v1.2.4": 40 });
  } finally {
    rmSync(dir, { recursive: true });
  }
});

test("every file with notes can be read", () => {
  const folder = new URL("../../releases/", import.meta.url);
  for (const name of existsSync(folder) ? readdirSync(folder) : []) {
    assert.match(name, /^v\d+\.\d+\.\d+\.md$/);
    assert.ok(read(readFileSync(new URL(name, folder), "utf8")).notes, name);
  }
});

test("the installer knows which release it came with", () => {
  assert.throws(() => sameInstaller("v1.2.0", "1.1.9"), /Set its version to 1\.2\.0/);
  sameInstaller("v1.2.0", "1.2.0");
  assert.match(readFileSync(new URL("../releases/notes.mjs", import.meta.url), "utf8"), /\n {2}sameInstaller\(version, installer\);\n/);
});

test("a release that running installs would refuse is not published", async () => {
  const dir = mkdtempSync(join(tmpdir(), "harbor-keys-")), of = (name) => readFileSync(new URL(`../../${name}`, import.meta.url), "utf8");
  const sign = (by, folder, version) => {
    mkdirSync(join(dir, by), { recursive: true });
    cpSync(join(folder, "SHA256SUMS"), join(dir, by, "sums"));
    execFileSync(new URL("sign.sh", import.meta.url).pathname, [join(dir, by), "sums", `https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/tags/${version}`, "https://token.actions.githubusercontent.com"], { stdio: "pipe" });
    cpSync(join(dir, by, "sums.sigstore.json"), join(folder, "SHA256SUMS.sigstore.json"));
  };
  /** A release as it is built, with the keys of this test in the place of Sigstore's. */
  const release = (version, by, installer, updater = installer) => {
    const at = join(dir, version), work = join(dir, `${version}-package`), pem = (k) => readFileSync(join(dir, k, "authority.pem"), "utf8").trim();
    const point = (k) => execFileSync("openssl", ["pkey", "-pubin", "-in", join(dir, k, "authority.pub"), "-outform", "der"]).subarray(-97).toString("hex");
    mkdirSync(join(work, "package/installer/lib"), { recursive: true });
    mkdirSync(at);
    const put = (text, list, start) => { assert.match(text, start); return text.replace(start, () => list); };
    writeFileSync(join(work, "package/package.json"), '{"type":"module"}');
    writeFileSync(join(work, "package/installer/lib/signature.mjs"), put(of("installer/lib/signature.mjs"), `export const AUTHORITIES = ${JSON.stringify(installer.map(pem))};`, /^export const AUTHORITIES = \[[^\]]+\];$/m));
    execFileSync("tar", ["-czf", join(at, "harbor-install.tgz"), "-C", work, "package"]);
    const template = build({ version, program: "0".repeat(64) }), { Code } = template.Resources.Updater.Properties;
    Code.ZipFile = put(Code.ZipFile, `AUTHORITIES = [${updater.map((k) => `bytes.fromhex("${point(k)}")`)}]`, /^AUTHORITIES = \[[^\]]+\]$/m);
    const files = { "harbor.json": JSON.stringify(template), "latest.json": JSON.stringify({ version }) };
    for (const [name, body] of Object.entries(files)) writeFileSync(join(at, name), body);
    writeFileSync(join(at, "SHA256SUMS"), Object.entries(files).map(([name, body]) => `${sha256(body)}  ${name}\n`).join(""));
    sign(by, at, version);
    return at;
  };
  try {
    writeFileSync(join(dir, "SHA256SUMS"), "");
    for (const by of ["old", "new"]) sign(by, dir, "v0.0.1");
    const before = release("v1.0.0", "old", ["old"]), brings = release("v1.1.0", "old", ["old", "new"]), after = release("v1.2.0", "new", ["old", "new"]);
    assert.deepEqual([await refusing(brings, brings), await refusing(before, brings), await refusing(after, after), await refusing(brings, after)], [[], [], [], []]);
    // The key changed, and the release before doesn't know it.
    assert.deepEqual(await refusing(before, after), ["the installer of v1.0.0", "the updater of v1.0.0"]);
    // Only one of the two lists was changed.
    const half = release("v1.3.0", "new", ["old", "new"], ["old"]);
    assert.deepEqual(await refusing(half, half), ["the updater of v1.3.0"]);
    const run = (last) => execFileSync("node", [new URL("../releases/accepted.mjs", import.meta.url).pathname, "--dist", after, "--last", last], { encoding: "utf8", stdio: "pipe" });
    assert.match(run(join(dir, "nothing")), /It is the first one/);
    assert.match(run(brings), /the one before accept/);
    assert.throws(() => run(before), /refused by the installer of v1\.0\.0 and the updater of v1\.0\.0\. Nothing was published/);
  } finally {
    rmSync(dir, { recursive: true });
  }
});

test("what signs or publishes runs nothing of the project, and nothing is published before installs were asked", () => {
  const jobs = Object.fromEntries(readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8").replace(/^ *#.*\n/gm, "").split("\njobs:\n")[1].split(/^ {2}(?=\w+:\n)/m).slice(1).map((job) => [job.split(":")[0], job]));
  assert.deepEqual(Object.keys(jobs), ["build", "sign", "check", "publish", "template"]);
  for (const [job, before] of [["sign", "build"], ["check", "sign"], ["publish", "check"], ["template", "publish"]]) assert.match(jobs[job], new RegExp(`\\n    needs: ${before}\\n`));
  for (const job of ["sign", "publish"]) assert.ok(!/actions\/checkout|node |npm|infra\//.test(jobs[job]), job);
  assert.match(readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8"), /^concurrency:\n(?: *#.*\n)* {2}group: release\n {2}cancel-in-progress: false\n/m, "one release at a time");
  const order = ["cosign verify-blob", "No newer release came out", "attest-build-provenance", "gh release create"].map((what) => jobs.publish.indexOf(what));
  assert.ok(order[0] > 0 && order.every((at, n) => !n || at > order[n - 1]), `${order}`);
  // The next release waits for this whole workflow, so nothing in it may wait for a person or for another one.
  for (const [job, text] of Object.entries(jobs)) assert.ok(!/\n    (environment|concurrency):/.test(text), job);
  assert.deepEqual(Object.keys(jobs).filter((job) => /id-token: write/.test(jobs[job])), ["sign", "publish"]);
  for (const job of ["build", "check"]) assert.ok(!/: write/.test(jobs[job]), job);
  assert.match(jobs.check, /node infra\/releases\/accepted\.mjs --dist dist --last "\$RUNNER_TEMP\/last"\n/);
});

test("a release that is out starts the workflow that puts its template up, on its tag", () => {
  const of = (name) => readFileSync(new URL(`../../.github/workflows/${name}.yml`, import.meta.url), "utf8");
  assert.match(of("release"), /\n      actions: write.*\n    steps:\n      - run: gh workflow run install-page\.yml --ref "\$GITHUB_REF_NAME"\n/);
  const flow = of("install-page");
  assert.match(flow, /\non:\n  workflow_dispatch:\n\npermissions: \{\}\n/);
  assert.match(flow, /\n    if: contains\(vars\.DEPLOYS, 'releases'\) && github\.ref_type == 'tag'\n/);
  assert.match(flow, /\n    environment: releases\n    concurrency:\n      group: releases-bucket\n      cancel-in-progress: false\n/);
  const order = ["infra/fetch-release.sh", "configure-aws-credentials", "node infra/releases/publish.mjs"].map((what) => flow.indexOf(what));
  assert.ok(order[0] > 0 && order[1] > order[0] && order[2] > order[1], "the signature is checked first");
});

/** Runs a step of the release workflow here, with programs of this test in the place of GitHub's. */
function step(name, { cwd, programs, environment = {} }) {
  const lines = readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8").split("\n"), from = lines.indexOf(`      - name: ${name}`);
  assert.ok(from > 0, name);
  const run = lines.indexOf("        run: |", from) + 1, ends = lines.findIndex((l, n) => n >= run && l && !l.startsWith("          "));
  const bin = mkdtempSync(join(tmpdir(), "harbor-step-"));
  try {
    for (const [program, does] of Object.entries(programs)) writeFileSync(join(bin, program), `#!/bin/bash\n${does}\n`, { mode: 0o755 });
    const { status, stdout, stderr } = spawnSync("bash", ["-e", "-c", lines.slice(run, ends).map((l) => l.slice(10)).join("\n")], { cwd: cwd ?? bin, encoding: "utf8", env: { PATH: `${bin}:${process.env.PATH}`, RUNNER_TEMP: bin, GITHUB_REPOSITORY: "CoderHelm/harbor", GITHUB_REF_NAME: "v1.10.0", ...environment } });
    return { status, said: stdout + stderr };
  } finally {
    rmSync(bin, { recursive: true });
  }
}

test("a release that isn't newer than the one that is out by then is not published", () => {
  const asked = (gh) => step("No newer release came out meanwhile", { programs: { gh } });
  assert.equal(asked("echo v1.9.9").status, 0);
  assert.equal(asked('echo "gh: Not Found (HTTP 404)" >&2; exit 1').status, 0, "the first one");
  for (const out of ["v1.10.0", "v1.10.1", "v1.11.0", "v2.0.0"]) assert.match(asked(`echo ${out}`).said, new RegExp(`v1\\.10\\.0 is not newer than ${out.replaceAll(".", "\\.")}`));
  const down = asked('echo "gh: HTTP 503" >&2; exit 1');
  assert.ok(down.status !== 0 && down.said.includes("503"));
});

test("only the files on the signed list are published", () => {
  const dir = mkdtempSync(join(tmpdir(), "harbor-out-"));
  try {
    for (const name of ["harbor.json", "harbor.zip"]) writeFileSync(join(dir, name), name);
    writeFileSync(join(dir, "SHA256SUMS.sigstore.json"), "{}");
    writeFileSync(join(dir, "SHA256SUMS"), ["harbor.zip", "harbor.json"].map((name) => `${sha256(name)}  ${name}\n`).join(""));
    const looks = (cosign = 'echo "$@" > "$RUNNER_TEMP/asked"; cat "$RUNNER_TEMP/asked"') => step("The files are the signed ones, and no others", { cwd: dir, programs: { cosign } });
    const good = looks();
    assert.equal(good.status, 0, good.said);
    assert.match(good.said, /--certificate-identity https:\/\/github\.com\/CoderHelm\/harbor\/\.github\/workflows\/release\.yml@refs\/tags\/v1\.10\.0 .*-repository CoderHelm\/harbor .*-ref refs\/tags\/v1\.10\.0 .*-trigger push SHA256SUMS/);
    assert.notEqual(looks("exit 1").status, 0, "another signature");
    writeFileSync(join(dir, "more.sh"), "");
    assert.match(looks().said, /not those on the signed list/);
    rmSync(join(dir, "more.sh"));
    rmSync(join(dir, "harbor.zip"));
    assert.match(looks().said, /not those on the signed list/);
  } finally {
    rmSync(dir, { recursive: true });
  }
});

test("install.sh gives up on a download that is too large or never ends", async () => {
  const server = createServer((request, reply) => {
    if (request.url === "/drips") { const drip = setInterval(() => reply.write("."), 50); reply.on("close", () => clearInterval(drip)); return; }
    reply.write("a".repeat(3_000_000));
    reply.end(request.url === "/large" ? "a".repeat(3_000_000) : "");
  }).listen(0, "127.0.0.1");
  await new Promise((done) => { server.on("listening", done); });
  try {
    const own = readFileSync(new URL("../../install.sh", import.meta.url), "utf8").match(/^get\(\) \{ (.+)$/m)[1];
    assert.match(own, /--max-time 120 /);
    // The same line, but without encryption, a second try or two minutes to wait.
    const get = own.replaceAll("=https", "=http").replace("--retry 5", "--retry 0").replace("--max-time 120", "--max-time 1");
    const ask = (path) => new Promise((done) => { execFile("sh", ["-c", `get() { ${get}\nget -o /dev/null http://127.0.0.1:${server.address().port}${path}`], (error) => done(error?.code ?? 0)); });
    assert.deepEqual([await ask("/fits"), await ask("/large"), await ask("/drips")], [0, 63, 28]);
  } finally {
    server.closeAllConnections();
    server.close();
  }
});

test("only a pushed tag starts the workflow that signs, and nobody can call it", () => {
  const flow = readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8");
  assert.deepEqual(flow.match(/^on:\n((?: .*\n)+)/m)[1], '  push:\n    tags: ["v*"]\n');
  assert.equal(flow.match(/^"?on"?:/gm).length, 1);
  assert.ok(!/workflow_call|workflow_dispatch|pull_request/.test(flow));
  // Both scripts that ask cosign ask it who ran the workflow, too.
  for (const name of ["install.sh", "infra/fetch-release.sh"]) {
    const script = readFileSync(new URL(`../../${name}`, import.meta.url), "utf8");
    assert.equal(script.match(/cosign verify-blob/g).length, 1, name);
    for (const flag of [/-repository "\$(REPO|repo)"/, /-ref "refs\/tags\/\$(VERSION|version)"/, /-trigger push /]) assert.match(script, new RegExp(`--certificate-github-workflow${flag.source}`), name);
  }
});

test("a release is built only with its notes", () => {
  const flow = readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8");
  const [first, then] = ["node infra/releases/notes.mjs", "infra/package.sh"].map((s) => flow.indexOf(s));
  assert.ok(first > 0 && then > first && flow.includes('infra/package.sh "$GITHUB_REF_NAME" dist "$RUNNER_TEMP/notes.json"'));
});
