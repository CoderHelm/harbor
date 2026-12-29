import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { build, sha256 } from "../build.mjs";
import { deploys } from "../lib/deploys.mjs";
import { ADDRESS, BUCKET, FILES, publisher, releases } from "../lib/releases.mjs";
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
  const last = { latest: { version: "v1.1.0", restarts: { "v1.0.0": 20 } }, template: before };
  const say = (text, more = {}) => notes({ version: "v1.2.0", text, template: now, last, ...more });
  assert.deepEqual(say("New things.\n"), { notes: "New things.", restarts: { "v1.0.0": 20 }, minutes: {} });
  assert.throws(() => say("Restarts the database: 10 seconds\n\nNew things."), /does not restart/);
  const changes = [
    (t) => { t.Resources.Database.Properties.EngineVersion = "16.1"; },
    (t) => { t.Resources.DatabaseWriter.Properties.DBInstanceClass = "db.r8g.large"; },
  ];
  for (const change of changes) {
    const template = structuredClone(before);
    change(template);
    assert.throws(() => say("New things.", { last: { ...last, template } }), /so it restarts/);
    assert.deepEqual(say("Restarts the database: 10 seconds\n\nNew things.", { last: { ...last, template } }), { notes: "New things.", restarts: { "v1.0.0": 20, "v1.2.0": 10 }, minutes: {} });
  }
  // The first release has nothing to be compared with, and nobody updates to it.
  assert.deepEqual(say("Restarts the database: 10 seconds\nNew things.", { last: undefined }), { notes: "New things.", restarts: {}, minutes: {} });
  assert.throws(() => say("Restarts the database: a little"), /has to read like/);
  assert.throws(() => say("  \n"), /says nothing/);
  assert.throws(() => say("a".repeat(3501)), /longer than/);
  assert.throws(() => say("New.", { last: { ...last, latest: { version: "v1.2.0" } } }), /is not newer/);
  assert.ok(newer("v1.10.0", "v1.9.9") && !newer("v1.9.9", "v1.10.0"));
  assert.ok(restarts(now).length > 100, "the settings are found in the template");
});

test("a release says how long its slow steps take, beside a restart or alone", () => {
  const template = build({ version: "v1.2.0", program: "0".repeat(64) });
  const last = { latest: { version: "v1.1.0", minutes: { "v1.0.0": 12 } }, template };
  const say = (text) => notes({ version: "v1.2.0", text, template, last });
  assert.deepEqual(say("Slow steps: 40 minutes\n\nNew things."), { notes: "New things.", restarts: {}, minutes: { "v1.0.0": 12, "v1.2.0": 40 } });
  assert.deepEqual(say("New things.\nSlow steps: 40 minutes"), { notes: "New things.\nSlow steps: 40 minutes", restarts: {}, minutes: { "v1.0.0": 12 } });
  const both = ["Restarts the database: 10 seconds", "Slow steps: 40 minutes"];
  for (const lines of [both, [...both].reverse()]) assert.deepEqual(read(`${lines.join("\n")}\n\nNew things.`), { seconds: 10, minutes: 40, notes: "New things." });
  assert.throws(() => read("Slow steps: forty minutes\nNew."), /has to read like "Slow steps/);
  assert.throws(() => read("Slow steps: 4 minutes\nSlow steps: 5 minutes\nNew."), /be there once/);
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
