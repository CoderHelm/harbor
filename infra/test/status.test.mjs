/** The status page's stack and command, with AWS replaced by a small one in memory. */
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { test } from "node:test";
import { whole } from "../build.mjs";
import { main } from "../status/status.mjs";
import { template } from "../status/template.mjs";

const made = template();
const statements = (id) => made.Resources[id].Properties.Policies.flatMap((p) => (p["Fn::If"]?.[1] ?? p).PolicyDocument.Statement);
const actions = (id) => statements(id).flatMap((s) => s.Action).sort();

function account({ there, clash = 0 } = {}) {
  const calls = [], said = [], files = {}, stack = { StackStatus: "CREATE_COMPLETE", Outputs: [{ OutputKey: "Bucket", OutputValue: "bucket" }, { OutputKey: "Address", OutputValue: "https://status.example.com" }] };
  let now = there && { ...stack, Parameters: there }, n = 0;
  const after = (args, name) => args[args.indexOf(name) + 1];
  const io = {
    env: {}, say: (t) => said.push(t), ask: async () => "yes", wait: async () => {}, now: () => Date.parse("2027-01-05T10:00:00Z"), id: () => `it-${++n}`, awsInTerminal: () => true,
    aws: async (args) => {
      calls.push(args);
      const key = after(args, "--key");
      if (args[1] === "describe-stacks") { if (!now) throw new Error("Stack with id x does not exist"); return { Stacks: [now] }; }
      if (args[1] === "create-stack") now = { ...stack, Parameters: JSON.parse(after(args, "--parameters")) };
      if (args[1] === "get-object") { writeFileSync(args.at(-1), files[key]); return { ETag: `"${files[key].length}"` }; }
      if (args[1] === "put-object") {
        if (args.includes("--if-none-match") && files[key]) throw new Error("An error occurred (PreconditionFailed)");
        if (args.includes("--if-match") && clash-- > 0) throw new Error("An error occurred (PreconditionFailed)");
        files[key] = readFileSync(after(args, "--body"));
      }
      return {};
    },
  };
  return { io, said, files, did: (name) => calls.filter((c) => c[1] === name), told: () => JSON.parse(files["incidents.json"]) };
}

test("it is a stack of its own that can touch nothing of Harbor's", () => {
  assert.ok(JSON.stringify(made).length < 51_200, "larger ones need a bucket to come from");
  assert.deepEqual(actions("CheckRole"), ["cloudwatch:DescribeAlarms", "lambda:GetFunctionConfiguration", "logs:CreateLogStream", "logs:PutLogEvents", "s3:GetObject", "s3:ListBucket", "s3:PutObject", "ses:GetAccount", "ssm:GetParameter"]);
  assert.deepEqual(statements("Writer").flatMap((s) => s.Resource), [{ "Fn::Sub": "${Files.Arn}/incidents.json" }]);
  assert.equal(made.Resources.Files.Properties.PublicAccessBlockConfiguration.RestrictPublicBuckets, true);
});

test("the alarms it asks about are alarms that Harbor has", () => {
  const has = Object.values(whole({ version: "v1.0.0", program: "0" }).Resources).filter((r) => r.Type === "AWS::CloudWatch::Alarm").map((r) => r.Properties.AlarmName["Fn::Sub"].split("}-")[1]);
  const asked = [...readFileSync(new URL("../status/check.py", import.meta.url), "utf8").matchAll(/works\("\w+", \[([^\]]+)\]/g)].flatMap((m) => JSON.parse(`[${m[1]}]`));
  assert.equal(asked.length, 6);
  assert.deepEqual(asked.filter((a) => !has.includes(a)), []);
});

test("making it again keeps what was written and what was chosen", async () => {
  const it = account();
  assert.equal(await main(["make", "--watch", "harbor.example.com", "--install", "harbor-prod"], it.io), 0);
  assert.deepEqual(Object.keys(it.files).sort(), ["incidents.json", "index.html", "inter.woff2", "status.css", "status.js"]);
  await main(["open", "Payments are slow", "--parts", "payments", "--text", "We are looking."], it.io);
  assert.equal(await main(["make", "--watch", "harbor.example.com"], it.io), 0);
  const given = JSON.parse(it.did("update-stack")[0][it.did("update-stack")[0].indexOf("--parameters") + 1]);
  assert.deepEqual(given.find((p) => p.ParameterKey === "Install"), { ParameterKey: "Install", UsePreviousValue: true });
  assert.equal(it.told().incidents.length, 1);
  assert.equal(it.told().home, "https://harbor.example.com");
});

test("an incident is opened, told about and closed, also when two people write at once", async () => {
  const it = account({ there: [], clash: 2 });
  it.files["incidents.json"] = Buffer.from('{"incidents":[]}');
  await main(["open", "Payments are slow", "--parts", "payments", "--text", "We are looking."], it.io);
  await main(["update", "it-3", "--text", "The provider answers late."], it.io);
  await main(["close", "it-3", "--text", "All is well."], it.io);
  const [i] = it.told().incidents;
  assert.deepEqual([i.title, i.parts, i.begun, i.ended], ["Payments are slow", ["payments"], "2027-01-05T10:00:00Z", "2027-01-05T10:00:00Z"]);
  assert.deepEqual(i.updates.map((u) => u.text), ["We are looking.", "The provider answers late.", "All is well."]);
  await assert.rejects(main(["update", "it-3", "--text", "More"], it.io), /was closed/);
  await assert.rejects(main(["close", "nothing", "--text", "More"], it.io), /no incident nothing/);
  await assert.rejects(main(["open", "Doors", "--parts", "doors", "--text", "x"], it.io), /no part doors/);
  await assert.rejects(main(["open", "Doors"], it.io), /--text/);
});
