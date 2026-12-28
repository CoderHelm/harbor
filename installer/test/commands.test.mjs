import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { test } from "node:test";
import { main, options } from "../lib/commands.mjs";
import { fetchRelease } from "../lib/release.mjs";

/** An AWS account in memory: it answers what the installer asks and remembers what it changed. */
function account({ stack, statuses = [], changes = [], answers = [], cause = "bad column" } = {}) {
  const calls = [], said = [];
  let now = stack;
  const io = {
    calls, said, env: {}, wait: async () => {}, say: (t) => said.push(t), awsInTerminal: () => true,
    ask: async (q, usual = "") => { calls.push(["ask", q]); return answers.length ? answers.shift() || usual : usual; },
    fetchRelease: async (v) => ({ version: v === "latest" ? "v1.1.0" : v, template: "{}" }),
    aws: async (args) => {
      calls.push(args);
      const name = args[1];
      if (name === "get-caller-identity") return { Account: "123456789012", Arn: "arn:aws:iam::123456789012:user/ada" };
      if (name === "describe-stacks") {
        if (!now) throw new Error(`Stack with id ${args[3]} does not exist`);
        if (statuses.length) now = { ...now, StackStatus: statuses.shift() };
        return { Stacks: [now] };
      }
      if (name === "create-stack") now = running("CREATE_COMPLETE");
      if (name === "describe-change-set") return { Status: "CREATE_COMPLETE", Changes: changes.map((ResourceChange) => ({ ResourceChange })) };
      if (name === "get-template-summary") return { Parameters: [{ ParameterKey: "AdminEmail" }] };
      if (name === "describe-stack-events") return { StackEvents: [{ LogicalResourceId: "Api", ResourceStatus: "UPDATE_FAILED", ResourceStatusReason: "cancelled" }, { LogicalResourceId: "Migration", ResourceStatus: "UPDATE_FAILED", ResourceStatusReason: cause }] };
      if (name === "describe-events") return { OperationEvents: [{ LogicalResourceId: "Files", ValidationStatusReason: "the bucket already exists" }] };
      if (name === "describe-stack-resources") {
        const PhysicalResourceId = { DeployRole: "the-role", Boundary: "arn:the-limit" }[args[args.indexOf("--logical-resource-id") + 1]];
        if (!PhysicalResourceId) throw new Error("Resource Database does not exist for stack harbor-club");
        return { StackResources: [{ PhysicalResourceId }] };
      }
      if (name === "describe-db-cluster-snapshots") return { DBClusterSnapshots: [{ DBClusterSnapshotIdentifier: "older", SnapshotCreateTime: "2030-01-01" }, { DBClusterSnapshotIdentifier: "newest", SnapshotCreateTime: "2030-02-01" }] };
      if (name === "describe-alarms") return { MetricAlarms: [] };
      return {};
    },
  };
  return { io, did: (name) => calls.filter((c) => c[1] === name) };
}
const running = (StackStatus = "CREATE_COMPLETE") => ({
  StackId: "arn:stack", StackStatus, Parameters: [{ ParameterKey: "AdminEmail" }, { ParameterKey: "Gone" }],
  Outputs: [{ OutputKey: "Version", OutputValue: "v1.0.0" }, { OutputKey: "Address", OutputValue: "https://x.example.com" }, { OutputKey: "FailingAlarm", OutputValue: "arn:alarm" }],
});
const cleaned = (it) => assert.equal(it.did("create-bucket").length, it.did("delete-bucket").length);

test("an install asks, waits for a yes, and leaves no bucket behind", async () => {
  const it = account({ answers: ["", "", "not an email", "ada@example.com", "no", "yes"] });
  assert.equal(await main([], it.io), 0);
  const made = it.did("create-stack")[0];
  const given = JSON.parse(made[made.indexOf("--parameters") + 1]);
  assert.deepEqual(given.find((p) => p.ParameterKey === "AdminEmail").ParameterValue, "ada@example.com");
  assert.equal(given.find((p) => p.ParameterKey === "DatabaseMin"), undefined, "the template keeps the database awake");
  assert.match(it.io.said.at(-1), /https:\/\/x\.example\.com/);
  cleaned(it);
});

test("a new install leaves the account's number out of its names, when the release knows how", async () => {
  for (const [template, wanted] of [['{"Parameters":{"AccountInNames":{}}}', "off"], ["{}", undefined]]) {
    const it = account();
    it.io.fetchRelease = async () => ({ version: "v1.1.0", template });
    await main(["install", "--yes", "--email", "ada@example.com"], it.io);
    const made = it.did("create-stack")[0];
    assert.equal(JSON.parse(made[made.indexOf("--parameters") + 1]).find((p) => p.ParameterKey === "AccountInNames")?.ParameterValue, wanted);
  }
});

test("an install can start from the database of an earlier one", async () => {
  const it = account();
  await main(["install", "--yes", "--email", "ada@example.com", "--restore", "newest"], it.io);
  const made = it.did("create-stack")[0];
  assert.deepEqual(JSON.parse(made[made.indexOf("--parameters") + 1]).find((p) => p.ParameterKey === "RestoreFromSnapshot"), { ParameterKey: "RestoreFromSnapshot", ParameterValue: "newest" });
});

test("a no makes nothing", async () => {
  const it = account({ answers: ["", "", "ada@example.com", "", "no"] });
  assert.equal(await main([], it.io), 1);
  assert.equal(it.did("create-bucket").length + it.did("create-stack").length, 0);
});

test("an install that is there is never installed over", async () => {
  const it = account({ stack: running() });
  await assert.rejects(main(["--yes", "--email", "ada@example.com"], it.io), /already installed/);
});

test("an update keeps the answers, drops ones that are gone, and is watched", async () => {
  const it = account({ stack: running(), statuses: ["CREATE_COMPLETE", "UPDATE_IN_PROGRESS", "UPDATE_COMPLETE"] });
  assert.equal(await main(["update", "--yes"], it.io), 0);
  const set = it.did("create-change-set")[0];
  assert.deepEqual(JSON.parse(set[set.indexOf("--parameters") + 1]), [{ ParameterKey: "AdminEmail", UsePreviousValue: true }]);
  assert.equal(JSON.parse(set[set.indexOf("--rollback-configuration") + 1]).RollbackTriggers[0].Arn, "arn:alarm");
  cleaned(it);
});

test("an update that would replace the database is refused, also with --yes", async () => {
  const it = account({ stack: running(), changes: [{ ResourceType: "AWS::RDS::DBCluster", LogicalResourceId: "Database", Action: "Modify", Replacement: "True" }] });
  await assert.rejects(main(["update", "--yes"], it.io), /Database, which holds your data/);
  assert.equal(it.did("execute-change-set").length, 0);
  assert.equal(it.did("delete-change-set").length, 1);
  cleaned(it);
});

test("an update that restarts the database says so before the question", async () => {
  const details = (Name) => [{ Target: { Attribute: "Properties", Name } }];
  for (const [change, told] of [
    [{ ResourceType: "AWS::RDS::DBClusterParameterGroup", LogicalResourceId: "DatabaseSettings" }, true],
    [{ ResourceType: "AWS::RDS::DBCluster", LogicalResourceId: "Database", Details: details("EngineVersion") }, true],
    [{ ResourceType: "AWS::RDS::DBCluster", LogicalResourceId: "Database", Details: details("BackupRetentionPeriod") }, false],
  ]) {
    const it = account({ stack: running(), changes: [{ Action: "Modify", Replacement: "False", ...change }], answers: ["no"] });
    await main(["update", "--name", "club", "--region", "us-east-1"], it.io);
    assert.equal(it.io.said.some((line) => /The database restarts/.test(line)), told, JSON.stringify(change));
  }
});

test("an update that changes what Harbor may do says how, when the update role is attached, and goes with another", async () => {
  const changes = [{ ResourceType: "AWS::IAM::ManagedPolicy", LogicalResourceId: "Boundary", Action: "Modify", Replacement: "False" }];
  const attached = { ...running(), RoleARN: "arn:aws:iam::123456789012:role/harbor-update/prod/harbor-prod-DeployRole-x" };
  const it = account({ stack: attached, changes });
  await assert.rejects(main(["update", "--yes"], it.io), /update --name prod --region us-east-1 --version v1\.1\.0 --role </);
  assert.deepEqual([it.did("execute-change-set").length, it.did("delete-change-set").length], [0, 1]);
  cleaned(it);
  // With a role of one's own, or with none attached, it goes on. So does any other update.
  for (const [stack, given, more] of [[attached, changes, ["--role", "arn:aws:iam::123456789012:role/mine"]], [running(), changes, []], [attached, [], []]]) {
    const other = account({ stack, changes: given, statuses: ["CREATE_COMPLETE", "UPDATE_COMPLETE", "UPDATE_COMPLETE"] });
    assert.equal(await main(["update", "--yes", ...more], other.io), 0);
    const set = other.did("create-change-set")[0];
    assert.equal(set[set.indexOf("--role-arn") + 1], more[1] ?? set[0]);
  }
});

test("an update that failed says the cause and not the clean-up", async () => {
  const it = account({ stack: running(), statuses: ["CREATE_COMPLETE", "UPDATE_ROLLBACK_COMPLETE"] });
  await assert.rejects(main(["update", "--yes"], it.io), (e) => /Migration: bad column/.test(e.message) && !/cancelled/.test(e.message));
});

test("what AWS finds before it starts is said in its own words", async () => {
  const it = account({ statuses: ["ROLLBACK_COMPLETE"], cause: "Validation failed. Call DescribeEvents to retrieve the full list" });
  await assert.rejects(main(["--yes", "--email", "ada@example.com"], it.io), /Files: the bucket already exists/);
});

test("an older release is refused", async () => {
  await assert.rejects(main(["update", "--yes", "--version", "v0.9.0"], account({ stack: running() }).io), /only moves forward/);
});

test("deleting is typed out, also with --yes", async () => {
  const no = account({ stack: running() });
  assert.equal(await main(["uninstall", "--yes"], no.io), 1);
  assert.equal(no.did("delete-stack").length, 0);
  const sure = account({ stack: running(), answers: ["harbor-prod"], statuses: ["CREATE_COMPLETE", "DELETE_COMPLETE"] });
  assert.equal(await main(["uninstall", "--yes"], sure.io), 0);
  assert.equal(sure.did("delete-stack").length, 1);
  assert.deepEqual(sure.did("delete-role")[0].slice(2), ["--role-name", "the-role"]);
  assert.deepEqual(sure.did("delete-policy")[0].slice(2), ["--policy-arn", "arn:the-limit"]);
});

test("a firewall that AWS did not let go of is named after an uninstall in another region", async () => {
  const uninstalled = async (region, walls) => {
    const it = account({ stack: running(), answers: ["harbor-prod"], statuses: ["CREATE_COMPLETE", "DELETE_COMPLETE"] }), real = it.io.aws, said = [], asked = [];
    it.io.say = (line) => said.push(line);
    it.io.aws = async (args, o) => (args[0] === "wafv2" ? (asked.push(o.region), { WebACLs: walls.map((Name) => ({ Name })) }) : real(args, o));
    assert.equal(await main(["uninstall", "--yes", "--region", region], it.io), 0);
    return [asked, said.some((line) => line.includes("The firewall harbor-prod is left over"))];
  };
  assert.deepEqual(await uninstalled("eu-west-1", ["harbor-other", "harbor-prod"]), [["us-east-1"], true]);
  assert.deepEqual(await uninstalled("eu-west-1", ["harbor-prod2"]), [["us-east-1"], false]);
  assert.deepEqual(await uninstalled("us-east-1", ["harbor-prod"]), [[], false]);
});

test("options that make no sense are refused", () => {
  for (const args of [["--name", "Bad-Name"], ["--region", "moon"], ["--nmae", "x"], ["--name"], ["status", "extra"]]) assert.throws(() => options(args));
  assert.equal(options(["update", "--name=blue"]).name, "blue");
});

test("a template that is not the released one is refused", async () => {
  const files = (sum) => async (url) => new Response(url.endsWith("latest.json") ? '{"version":"v1.2.3"}' : url.endsWith("SHA256SUMS") ? `${sum}  harbor.json\n` : "{}");
  const right = createHash("sha256").update("{}").digest("hex");
  const signed = (_sums, _bundle, version) => version === "v1.2.3";
  assert.equal((await fetchRelease("latest", files(right), signed)).version, "v1.2.3");
  await assert.rejects(fetchRelease("latest", files("0".repeat(64)), signed), /not the one that was released/);
  await assert.rejects(fetchRelease("latest", files(right)), /The signature of v1\.2\.3 is not/);
  await assert.rejects(fetchRelease("../../evil", files(right)), /not a release/);
});

test("teams are listed, closed and helped only by saying who does it", async () => {
  const asked = [];
  const answering = (told) => {
    const it = account();
    it.io.aws = async (args) => {
      if (args[1] !== "invoke") return { Account: "123456789012", Arn: "arn:x" };
      asked.push([args[3], JSON.parse(args[args.indexOf("--payload") + 1])]);
      writeFileSync(args.at(-1), JSON.stringify(told));
      return { StatusCode: 200 };
    };
    return it;
  };
  const on = ["--name", "hosted", "--region", "us-east-1"];
  const team = { address: "tidewater", name: "Tidewater", state: "open", version: 22, bytes: 20 * 1024 * 1024, last_used_at: "2030-01-02T03:04:05Z", problem: null };
  const list = answering({ newest: 23, teams: [team, { ...team, address: "saltmarsh", version: 23, problem: "bad column" }] });
  assert.equal(await main(["teams", ...on], list.io), 0);
  assert.match(list.io.said.join("\n"), /tidewater +Tidewater +open +22, behind +20 MB +2030-01-02[^]*saltmarsh: bad column/);

  const help = answering({ url: "https://tidewater.app.example.com/sign-in#x", until: "2030-01-02T03:04:05Z" });
  await main(["teams", "help", "tidewater", "--by", "Robin", ...on], help.io);
  assert.match(help.io.said[0], /sign-in#x/);
  assert.deepEqual(asked, [["harbor-hosted-operator", { do: "list" }], ["harbor-hosted-operator", { do: "help", team: "tidewater", by: "Robin" }]]);

  await assert.rejects(main(["teams", "close", "tidewater", ...on], answering({}).io), /who you are/);
  await assert.rejects(main(["teams", "delete", "tidewater", "--by", "Robin", ...on], answering({}).io), /no "teams delete"/);
  await assert.rejects(main(["teams", "help", "tidewater", "--by", "Robin", ...on], answering({ problem: "Nobody in that team lets support in now." }).io), /lets support in/);
  assert.equal(asked.length, 3);
  assert.throws(() => options(["status", "tidewater"]), /not expected/);
  asked.length = 0;

  const copy = { id: "c1", made_at: "2030-01-02T03:04:05Z", bytes: 3 * 1024 * 1024, proved_at: "2030-01-03T03:04:05Z", proved_seconds: 12 };
  const copies = answering({ copies: [copy], restores: [{ asked_at: "2030-01-04T05:06:07Z", practice: false, source: "c1", by: "Robin", state: "failed", problem: "a part is missing" }] });
  await main(["teams", "copies", "tidewater", ...on], copies.io);
  assert.match(copies.io.said.join("\n"), /c1 +2030-01-02 03:04 +3 MB +put back to try it on 2030-01-03, in 12 seconds[^]*by Robin: failed, a part is missing/);

  const invite = answering({ invited: "ada@example.com", url: "https://app.example.com" });
  await main(["teams", "invite", "ada@example.com", "--by", "Robin", ...on], invite.io);
  assert.match(invite.io.said[0], /ada@example\.com can make a team/);
  assert.deepEqual(asked.pop()[1], { do: "invite", email: "ada@example.com", by: "Robin" });

  const restore = ["teams", "restore", "tidewater", "--by", "Robin", ...on];
  await assert.rejects(main([...restore, "--yes"], answering({}).io), /Say where from/);
  const back = answering({ restore: "r1" });
  await main([...restore, "--from", "c1", "--yes"], back.io);
  assert.match(back.io.said.at(-1), /works on until/);
  assert.deepEqual(asked.map((a) => a[1]), [{ do: "copies", team: "tidewater" }, { do: "restore", team: "tidewater", by: "Robin", from: "c1" }]);
});

test("status says whom the alarms reach, and who still has to confirm", async () => {
  const say = async (answer) => {
    const it = account({ stack: running() });
    it.io.aws = ((aws) => async (args) => {
      if (args[1] === "describe-stack-resources") return { StackResources: [{ PhysicalResourceId: "arn:topic" }] };
      if (args[1] === "list-subscriptions-by-topic") return answer();
      return aws(args);
    })(it.io.aws);
    await main(["status"], it.io);
    return it.io.said.join("\n");
  };
  const ada = { Endpoint: "ada@example.com", SubscriptionArn: "arn:topic:1" }, ben = { Endpoint: "ben@example.com", SubscriptionArn: "PendingConfirmation" };
  const both = await say(() => ({ Subscriptions: [ada, ben] }));
  assert.match(both, /ada@example\.com gets the alarms/);
  assert.match(both, /ben@example\.com has to press the link/);
  assert.match(await say(() => ({ Subscriptions: [ben] })), /NOBODY gets the alarms/);
  assert.match(await say(() => { throw new Error("not allowed"); }), /AWS does not say/);
});
