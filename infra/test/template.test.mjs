import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { build } from "../build.mjs";
import { may } from "../lib/may.mjs";
import { where } from "../lib/where.mjs";

const t = build({ version: "v1.2.3", program: "a".repeat(64) });
const of = (type) => Object.entries(t.Resources).filter(([, r]) => r.Type === type);
/** Everything a role may do in any kind of install. */
const statements = (role) => [["HoldsOne", "IsForAClub", "HasZone"], ["HoldsMany"]].flatMap((kind) => where(role.Properties.Policies, "IsDemo", ...kind).flatMap((p) => p.PolicyDocument.Statement));
const text = (v) => (typeof v === "string" ? v : JSON.stringify(v));

test("only the email has to be filled in", () => {
  const needed = Object.entries(t.Parameters).filter(([, p]) => p.Default === undefined).map(([n]) => n);
  assert.deepEqual(needed, ["AdminEmail"]);
  const shown = t.Metadata["AWS::CloudFormation::Interface"].ParameterGroups.flatMap((g) => g.Parameters);
  assert.deepEqual(shown.toSorted(), Object.keys(t.Parameters).toSorted());
});

test("the template fits CloudFormation's limits", () => {
  assert.ok(JSON.stringify(t).length < 800_000);
  assert.ok(Object.keys(t.Resources).length < 400);
  for (const [id, f] of of("AWS::Lambda::Function")) assert.ok(JSON.stringify(f.Properties.Environment).length < 4096, id);
});

test("every role of a function carries the boundary, and every function keeps its own log", () => {
  for (const [id, role] of of("AWS::IAM::Role")) {
    if (id !== "DeployRole") assert.deepEqual(role.Properties.PermissionsBoundary, { "Fn::If": ["UpdatesItself", { Ref: "Boundary" }, { Ref: "RolesBoundary" }] }, id);
  }
  for (const [id, f] of of("AWS::Lambda::Function")) assert.deepEqual(f.Properties.LoggingConfig, { LogGroup: { Ref: `${id}Log` } });
});

test("a role reaches everything only where AWS allows no narrower choice", () => {
  const open = { "ec2:CreateNetworkInterface": 1, "cloudformation:GetTemplateSummary": 1, "cognito-idp:CreateUserPool": 1, "cognito-idp:ListUserPools": 1, "lambda:GetAccountSettings": 1, "ses:GetAccount": 1 };
  for (const [id, role] of of("AWS::IAM::Role")) {
    if (id === "DeployRole") continue;
    for (const s of statements(role)) {
      if (s.Effect === "Allow" && [s.Resource].flat().includes("*")) assert.ok([s.Action].flat().some((a) => open[a]), `${id}: ${s.Action}`);
      assert.ok(![s.Action].flat().some((a) => a.includes("*")), `${id}: ${s.Action}`);
    }
  }
});

/** Of these resources, those that something in an install where these conditions are true would name. */
function named(yes, gone) {
  const names = (value) => {
    if (Array.isArray(value)) return value.flatMap(names);
    if (!value || typeof value !== "object") return [];
    const own = value.Ref ?? value["Fn::GetAtt"]?.[0];
    const inText = [value["Fn::Sub"]].flat().filter((v) => typeof v === "string").flatMap((v) => [...v.matchAll(/\$\{(\w+)/g)].map((m) => m[1]));
    return [...[own, ...inText].filter((n) => gone.includes(n)), ...Object.values(value).flatMap(names)];
  };
  return Object.entries(t.Resources).filter(([id, r]) => !gone.includes(id) && (!r.Condition || yes.includes(r.Condition)))
    .flatMap(([id, r]) => names(where(r.Properties, ...yes)).map((n) => `${id} names ${n}`));
}
const only = (...conditions) => Object.entries(t.Resources).filter(([, r]) => conditions.includes(r.Condition)).map(([id]) => id);

test("an install for one organization holds nothing made for many teams", () => {
  assert.equal(t.Parameters.Hosting.Default, "one");
  const many = only("HoldsMany", "SendsFromItsName", "MakesDatabases", "IsDemo");
  assert.ok(many.includes("TeamFilesRole") && many.includes("Operator") && many.includes("Sender"));
  assert.deepEqual(named(["HoldsOne", "IsForAClub"], many), []);
  const limit = where(t.Resources.Boundary, "HoldsOne");
  assert.ok(!JSON.stringify(limit).match(/harbor_team|Bypass|CreateUserPool/));
  // The one role that something here can take is the one for an update.
  const takes = limit.Properties.PolicyDocument.Statement.filter((s) => [s.Action].flat().some((a) => a.startsWith("sts:")));
  assert.deepEqual(takes.map((s) => [s.Action, s.Resource]), [["sts:AssumeRole", [{ "Fn::Sub": "arn:${AWS::Partition}:iam::${AWS::AccountId}:role/harbor-update/${Stage}/*" }]]]);
});

test("a server with many teams has no accounts of its own, never sleeps and is not lost by mistake", () => {
  assert.deepEqual(named(["HoldsMany", "MakesDatabases", "SendsFromItsName", "HasZone", "MakesCertificate", "HasHostname", "HasFirewall"], only("HoldsOne", "IsForAClub", "IsDemo")), []);
  const db = where(t.Resources.Database.Properties, "HoldsMany");
  assert.deepEqual([db.DeletionProtection, db.BackupRetentionPeriod], [true, 35]);
  assert.equal(where(t.Resources.Database.Properties, "HoldsOne").DeletionProtection, undefined);
  // One organization's is protected at the end, so that a first install that fails can be taken back by AWS alone.
  const { Condition, Properties, DependsOn } = t.Resources.Protected;
  assert.deepEqual([Condition, Properties.Kind, Properties.Cluster, Properties.Version], ["IsForAClub", "protected", { Ref: "Database" }, "v1.2.3"]);
  assert.ok(["Room", "FirstAdmin", "Worker"].every((id) => DependsOn.includes(id)));
  for (const id of ["Boundary", "HelperRole"]) {
    const lets = (...yes) => JSON.stringify(where(t.Resources[id].Properties, ...yes)).includes("rds:ModifyDBCluster");
    assert.deepEqual([lets("HoldsOne", "IsForAClub"), lets("HoldsOne", "IsDemo"), lets("HoldsMany")], [true, false, false], id);
  }
  assert.ok(!only("HoldsMany", "MakesDatabases").includes("Protected") && !only("HoldsOne", "IsDemo").includes("Protected"));
  const { RuleCondition, Assertions } = t.Rules.ManyTeamsNeed;
  assert.deepEqual(RuleCondition, { "Fn::Equals": [{ Ref: "Hosting" }, "many"] });
  assert.match(JSON.stringify(Assertions), /"DatabaseMin"},"0"/);
});

test("sign up is off, and needs the terms people agree to", () => {
  assert.equal(t.Parameters.SignUp.Default, "off");
  const { Assertions, RuleCondition } = t.Rules.SignUpNeeds;
  assert.deepEqual(RuleCondition, { "Fn::Equals": [{ Ref: "SignUp" }, "on"] });
  assert.equal(Assertions.length, 2);
  assert.deepEqual(only("HoldsMany", "SendsFromItsName", "MakesDatabases", "IsDemo").filter((n) => n.startsWith("SignUp")), []);
});

test("on a server with many teams a function reaches a team's files only by becoming that team", () => {
  const kinds = /\/(imports|exports|incoming|moves|photos|images|documents|events|outgoing|sent|(directory|reading)\/[a-z-]+)\//;
  for (const id of ["Api", "Worker", "Keeper", "Migrate", "Operator"]) {
    const own = where(t.Resources[`${id}Role`].Properties.Policies, "HoldsMany").flatMap((p) => p.PolicyDocument.Statement).filter((s) => s.Effect === "Allow");
    assert.ok(!own.some((s) => [s.Resource].flat().some((r) => kinds.test(text(r)))), id);
    assert.ok(own.some((s) => s.Action === "sts:AssumeRole"), id);
  }
  assert.ok(!only("HoldsMany", "MakesDatabases").includes("Teller") && t.Resources.Teller.Condition === "IsForAClub");
  const { TeamFilesRole: files, TeamDoor: door } = t.Resources;
  assert.ok(files.Properties.Policies[0].PolicyDocument.Statement[0].Resource.every((r) => kinds.test(text(r).replace("/jobs/", "/imports/"))));
  assert.deepEqual(door.Properties.PolicyDocument.Statement.map((s) => [s.Action, s.Resource]), [["sts:AssumeRole", { "Fn::GetAtt": ["TeamFilesRole", "Arn"] }]]);
});

// The policy put on for one team lets kinds of one length share a place, so the role itself has to name each kind.
test("the role for a team's files names every kind of file in full, and nothing else", () => {
  const list = readFileSync(new URL("../../crates/harbor-server/src/files.rs", import.meta.url), "utf8").match(/const TEAM_KINDS[^=]*= &\[([^\]]*)\]/)[1];
  const kinds = [...list.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  assert.ok(kinds.length > 15);
  const [read, write, kept, ...more] = t.Resources.TeamFilesRole.Properties.Policies[0].PolicyDocument.Statement;
  assert.deepEqual([t.Resources.TeamFilesRole.Properties.Policies.length, more], [1, []]);
  const places = (s) => [s.Resource].flat().map((r) => r["Fn::Sub"][0]).toSorted();
  const every = (names) => names.map((k) => `arn:\${AWS::Partition}:s3:::harbor-\${Stage}-files-\${Own}/${k}/*`).toSorted();
  assert.deepEqual(places(read), every(kinds));
  assert.deepEqual(places(write), every(kinds.filter((k) => !/answers|public|partial|replies|started|incoming/.test(k))));
  assert.deepEqual(places(kept), ["arn:${AWS::Partition}:s3:::harbor-${Stage}-kept-${Own}/kept/*"]);
});

test("what CloudFront keeps is kept for each address apart", () => {
  const many = where(t.Resources.Edge.Properties.DistributionConfig, "HoldsMany", "MakesDatabases", "HasHostname");
  assert.equal(many.DefaultCacheBehavior.CachePolicyId, "4135ea2d-6df8-44a3-9df3-4b5a84be39ad");
  assert.deepEqual(many.CacheBehaviors.map((b) => b.CachePolicyId), [{ Ref: "CacheForEach" }]);
  const key = t.Resources.CacheForEach.Properties.CachePolicyConfig.ParametersInCacheKeyAndForwardedToOrigin;
  assert.deepEqual(key.HeadersConfig, { HeaderBehavior: "whitelist", Headers: ["x-harbor-host"] });
});

test("CloudFront hands on the headers of Harbor as they are", () => {
  // The program says what a page may load and that only its own pages may use the camera. Nothing in front of it says otherwise.
  assert.deepEqual(of("AWS::CloudFront::ResponseHeadersPolicy"), []);
  for (const kind of ["HoldsOne", "HoldsMany"]) {
    const edge = where(t.Resources.Edge.Properties.DistributionConfig, kind, "MakesDatabases", "HasHostname");
    for (const b of [edge.DefaultCacheBehavior, ...(edge.CacheBehaviors ?? [])]) assert.equal(b.ResponseHeadersPolicyId, undefined, kind);
  }
});

test("the limits AWS sets for policies are kept in every kind of install", () => {
  // What the policy is once CloudFormation has filled in the names, with an account and a stage as long as they get.
  const filled = (v) => {
    if (Array.isArray(v)) return v.map(filled);
    if (!v || typeof v !== "object") return v;
    if (v.Ref || v["Fn::GetAtt"]) return "arn:aws:iam::123456789012:role/harbor-hosted-directory";
    if (v["Fn::Sub"]) return [v["Fn::Sub"]].flat()[0].replaceAll("${AWS::Partition}", "aws").replaceAll("${AWS::Region}", "us-east-1").replaceAll("${AWS::AccountId}", "123456789012").replaceAll("${Stage}", "hosted").replaceAll(/\$\{[^}]+\}/g, "0a1b2c3d4e5f");
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, filled(x)]));
  };
  const long = (value, kind) => JSON.stringify(filled(where(value, kind, "MakesDatabases", "AwayFromEdge", "HasZone", kind === "HoldsOne" && "IsForAClub"))).length;
  for (const kind of ["HoldsOne", "HoldsMany"]) {
    const boundary = long(t.Resources.Boundary.Properties.PolicyDocument, kind);
    assert.ok(boundary < 6144, `the boundary is ${boundary} in ${kind}`);
    for (const [id, r] of of("AWS::IAM::Role")) assert.ok(long(r.Properties.Policies, kind) < 10_240, `${id} is ${long(r.Properties.Policies, kind)} in ${kind}`);
  }
});

test("the web function can put a file in every folder it hands work over in", () => {
  const may = statements(t.Resources.ApiRole).filter((s) => [s.Action].flat().includes("s3:PutObject")).flatMap((s) => [s.Resource].flat()).map(text);
  for (const folder of ["jobs", "events", "updates/requests", "directory/requests", "reading/requests", "payments/asks"]) assert.ok(may.some((r) => r.includes(`/${folder}/*`)), folder);
});

test("the domain for email: a club's own install may add to SES and to its own zone, and change or delete nothing", () => {
  const all = (role, ...kind) => where(role.Properties.Policies, ...kind).flatMap((p) => p.PolicyDocument.Statement);
  const about = (kind) => all(t.Resources.UpdaterRole, ...kind).flatMap((s) => [s.Action].flat().filter((a) => /^(ses|route53):/.test(a)).map((a) => [a, s]));
  const found = about(["HoldsOne", "IsForAClub", "HasZone"]), rule = Object.fromEntries(found);
  assert.deepEqual(found.map(([a]) => a).sort(), ["route53:ChangeResourceRecordSets", "route53:GetHostedZone", "ses:CreateEmailIdentity", "ses:GetAccount", "ses:GetEmailIdentity", "ses:TagResource"]);
  assert.deepEqual(rule["route53:ChangeResourceRecordSets"].Condition, {
    "ForAllValues:StringLike": { "route53:ChangeResourceRecordSetsNormalizedRecordNames": "*._domainkey.*" },
    "ForAllValues:StringEquals": { "route53:ChangeResourceRecordSetsRecordTypes": "CNAME", "route53:ChangeResourceRecordSetsActions": "CREATE" },
  });
  assert.ok(text(rule["route53:ChangeResourceRecordSets"].Resource).includes("hostedzone/${HostedZone}"));
  assert.ok(rule["ses:CreateEmailIdentity"].Condition.StringEquals["aws:RequestTag/harbor:install"]);
  assert.ok(about(["HoldsOne", "IsForAClub"]).every(([a]) => a.startsWith("ses:")), "without a zone nothing of Route 53");
  for (const kind of [["HoldsMany", "HasZone"], ["HoldsOne", "IsDemo", "HasZone"]]) assert.deepEqual(about(kind), [], kind.join());
  const sends = (...kind) => all(t.Resources.DirectoryRole, ...kind).some((s) => [s.Action].flat().includes("ses:SendEmail"));
  assert.deepEqual([sends("HoldsOne", "IsForAClub"), sends("HoldsMany"), sends("HoldsOne", "IsDemo")], [true, false, false]);
});

test("the worker can send the payments of a monthly run and take in the answers", () => {
  const may = (action) => statements(t.Resources.WorkerRole).filter((s) => [s.Action].flat().includes(action)).flatMap((s) => [s.Resource].flat()).map(text).join(" ");
  assert.ok(may("s3:PutObject").includes("/payments/asks/*"));
  assert.ok(may("s3:GetObject").includes("/payments/answers/*"));
});

test("the function that calls providers marks a question before it asks, where nothing announces the mark", () => {
  const may = (action) => statements(t.Resources.TellerRole).filter((s) => [s.Action].flat().includes(action)).flatMap((s) => [s.Resource].flat()).map(text).join(" ");
  for (const action of ["s3:PutObject", "s3:GetObject"]) assert.ok(may(action).includes("/payments/begun/*"), action);
  assert.ok(!may("s3:DeleteObject").includes("/payments/begun/*"));
  const announced = t.Resources.Files.Properties.NotificationConfiguration.QueueConfigurations;
  assert.ok(text(announced).includes("payments/asks/") && !text(announced).includes("payments/begun"));
});

test("a notice that could not be read is kept for a month, and put back by the function that reads it", () => {
  const may = (action) => statements(t.Resources.TellerRole).filter((s) => [s.Action].flat().includes(action)).flatMap((s) => [s.Resource].flat()).map(text).join(" ");
  for (const action of ["s3:GetObject", "s3:PutObject", "s3:DeleteObject"]) for (const folder of ["notices", "payments/asks"]) assert.ok(may(action).includes(`/${folder}/*`), `${action} ${folder}`);
  const rules = t.Resources.Files.Properties.LifecycleConfiguration.Rules;
  assert.equal(rules.find((r) => r.Prefix === "notices/").ExpirationInDays, 30);
  assert.ok(!text(t.Resources.Files.Properties.NotificationConfiguration).includes("notices/"));
});

test("a payment is stopped by one side and asked for by the other, and each reads what the other wrote", () => {
  const may = (role, action) => statements(t.Resources[role]).filter((s) => [s.Action].flat().includes(action)).flatMap((s) => [s.Resource].flat()).map(text).join(" ");
  for (const role of ["ApiRole", "WorkerRole"]) {
    for (const [action, folder] of [["s3:PutObject", "stopped"], ["s3:GetObject", "stopped"], ["s3:GetObject", "asking"], ["s3:GetObject", "asks"], ["s3:GetObject", "answers"]]) assert.ok(may(role, action).includes(`/payments/${folder}/*`), `${role} ${action} ${folder}`);
    assert.ok(!may(role, "s3:PutObject").includes("/payments/asking/*") && !may(role, "s3:DeleteObject").includes("/payments/stopped/*"), role);
    assert.ok(may(role, "s3:DeleteObject").includes("/payments/answers/*"), `${role} records what waits`);
  }
  for (const [action, folder] of [["s3:PutObject", "asking"], ["s3:DeleteObject", "asking"], ["s3:GetObject", "stopped"]]) assert.ok(may("TellerRole", action).includes(`/payments/${folder}/*`), `${action} ${folder}`);
  for (const action of ["s3:PutObject", "s3:DeleteObject"]) assert.ok(!may("TellerRole", action).includes("/payments/stopped/*"), action);
});

test("photos can be stored, shown and replaced, and go with a copy of the demo", () => {
  const may = (role) => statements(t.Resources[role]).filter((s) => [s.Resource].flat().some((r) => text(r).includes("/photos/*"))).flatMap((s) => s.Action).toSorted();
  assert.deepEqual([...new Set(may("ApiRole"))], ["s3:DeleteObject", "s3:GetObject", "s3:PutObject"]);
  assert.deepEqual([...new Set(may("KeeperRole"))], ["s3:DeleteObject"]);
});

test("names keep the account's number in an old install and leave it out of a new one", () => {
  const known = { "AWS::AccountId": "123456789012", "AWS::StackId": "arn:aws:cloudformation:us-east-1:123456789012:stack/harbor-prod/0a1b2c3d-1111-2222-3333-444455556666", Stage: "prod", "AWS::Region": "us-east-1", "AWS::Partition": "aws" };
  const say = (v, on) => {
    if (typeof v === "string") return v;
    const [[how, x]] = Object.entries(v);
    if (how === "Ref") return known[x];
    if (how === "Fn::If") { assert.equal(x[0], "AccountInNames"); return say(x[on ? 1 : 2], on); }
    if (how === "Fn::Join") return x[1].map((p) => say(p, on)).join(x[0]);
    if (how === "Fn::Split") return say(x[1], on).split(x[0]);
    if (how === "Fn::Select") return say(x[1], on)[x[0]];
    assert.equal(how, "Fn::Sub");
    const [words, its] = Array.isArray(x) ? x : [x, {}];
    return words.replace(/\$\{([^}]+)\}/g, (_, name) => (name in its ? say(its[name], on) : known[name]));
  };
  const names = (on) => [t.Resources.Files.Properties.BucketName, t.Resources.ReleaseBucket.Properties.BucketName, t.Resources.SignInDomain.Properties.Domain].map((n) => say(n, on));
  assert.deepEqual(names(true), ["harbor-prod-files-123456789012-0a1b2c3d", "harbor-prod-release-123456789012-0a1b2c3d", "harbor-prod-123456789012"]);
  assert.deepEqual(names(false), ["harbor-prod-files-0a1b2c3d", "harbor-prod-release-0a1b2c3d", "harbor-prod-0a1b2c3d"]);
  // An update does not ask, so without an answer the names stay.
  assert.equal(t.Parameters.AccountInNames.Default, "on");
  const policy = t.Resources.Api.Properties.Environment.Variables.HARBOR_MAY_CALL;
  assert.equal(say(policy, false), "https://harbor-prod-files-0a1b2c3d.s3.us-east-1.amazonaws.com");
});

test("the deploy role of an install can make the function at the edge", () => {
  // AWS names no function before it exists, so a right for one name does not reach it.
  const making = statements(t.Resources.DeployRole).filter((s) => [s.Action].flat().includes("cloudfront:CreateFunction"));
  assert.ok(making.length > 0 && making.every((s) => s.Effect === "Allow" && s.Resource.includes("*") && !s.Condition));
});

test("the deploy role cannot loosen itself or the boundary", () => {
  const denied = statements(t.Resources.DeployRole).filter((s) => s.Effect === "Deny");
  const actions = denied.flatMap((s) => s.Action);
  for (const a of ["iam:PutRolePolicy", "iam:CreatePolicyVersion", "iam:DeleteRolePermissionsBoundary", "iam:SetDefaultPolicyVersion"]) assert.ok(actions.includes(a), a);
  for (const id of ["DeployRole", "Boundary"]) {
    assert.equal(t.Resources[id].Properties.RoleName ?? t.Resources[id].Properties.ManagedPolicyName, undefined, id);
  }
  const make = statements(t.Resources.DeployRole).find((s) => [s.Action].flat().includes("iam:CreateRole"));
  assert.deepEqual(make.Condition, { StringEquals: { "iam:PermissionsBoundary": { Ref: "Boundary" } } });
});

test("functions that reach the database have no way out, and the others cannot reach it", () => {
  const out = ["NatGateway", "InternetGateway", "Route", "VPCGatewayAttachment", "VPCPeeringConnection"].flatMap((kind) => of(`AWS::EC2::${kind}`));
  // The only ways out belong to the reader's own network, and are there only while it has a fixed address.
  assert.deepEqual(out.map(([id, r]) => [id, r.Condition]).toSorted(), ["ReaderEdgeOut", "ReaderGateway", "ReaderGatewayAttached", "ReaderInnerOut", "ReaderNat"].map((id) => [id, "HasReaderAddress"]));
  assert.ok(out.every(([, r]) => !/"(Network|Routes|Subnet1|Subnet2)"/.test(JSON.stringify(r.Properties))));
  const inside = of("AWS::Lambda::Function").filter(([, f]) => f.Properties.VpcConfig?.SubnetIds).map(([id]) => id).toSorted();
  assert.deepEqual(inside, ["Api", "Keeper", "Migrate", "Operator", "Worker"]);
  assert.equal(t.Resources.DatabaseWriter.Properties.PubliclyAccessible, false);
});

test("staff are invited, and sign in with two steps", () => {
  const pool = t.Resources.People.Properties;
  assert.equal(pool.AdminCreateUserConfig.AllowAdminCreateUserOnly, true);
  // With OPTIONAL the hosted sign-in page never offers to set the second step up.
  assert.equal(pool.MfaConfiguration, "ON");
  // A passkey stands for both steps only while it has to check the person.
  assert.deepEqual([pool.UserPoolTier, pool.WebAuthnUserVerification, pool.WebAuthnFactorConfiguration], ["ESSENTIALS", "required", "MULTI_FACTOR_WITH_USER_VERIFICATION"]);
});

test("the database and the files outlive the stack", () => {
  assert.equal(t.Resources.Database.DeletionPolicy, "Snapshot");
  assert.equal(t.Resources.Database.UpdateReplacePolicy, "Snapshot");
  // Kept when an install is deleted, and not when it never finished.
  assert.equal(t.Resources.Files.DeletionPolicy, "RetainExceptOnCreate");
  assert.equal(t.Resources.Files.UpdateReplacePolicy, "Retain");
  assert.equal(t.Resources.People.UpdateReplacePolicy, "Retain", "the list of staff is kept as well");
});

test("the log of the database holds no rows, and is kept no longer than the others", () => {
  const db = t.Resources.Database;
  assert.deepEqual(t.Resources[db.Properties.DBClusterParameterGroupName.Ref].Properties.Parameters, { log_error_verbosity: "terse" });
  // Set before the database writes its first line, and in an install that has the log already.
  assert.ok(db.DependsOn.includes("DatabaseLogDays"));
  const { Log, Days } = t.Resources.DatabaseLogDays.Properties;
  assert.equal(Log["Fn::Sub"], `/aws/rds/cluster/${db.Properties.DBClusterIdentifier["Fn::Sub"]}/postgresql`);
  assert.deepEqual([...new Set(of("AWS::Logs::LogGroup").map(([, g]) => g.Properties.RetentionInDays))], [Days]);
});

test("a bucket left by an earlier install is never in the way of a new one", () => {
  for (const [id, bucket] of of("AWS::S3::Bucket")) assert.ok(JSON.stringify(bucket.Properties.BucketName).includes("AWS::StackId"), id);
});

test("database changes run before the new program", () => {
  for (const id of ["Api", "Worker"]) assert.equal(t.Resources[id].DependsOn, "Migration");
  assert.ok(t.Resources.Migration.DependsOn.includes("DatabaseUsers"));
});

test("every request goes to Harbor, which checks it itself", () => {
  assert.deepEqual(of("AWS::ApiGatewayV2::Route").map(([, r]) => r.Properties.RouteKey), ["$default"]);
  assert.equal(of("AWS::ApiGatewayV2::Authorizer").length, 0);
});

test("only the directory function can read a client secret, and only it can answer for a directory", () => {
  const can = (action, on) => of("AWS::IAM::Role").filter(([id]) => id !== "DeployRole")
    .filter(([, r]) => statements(r).some((s) => s.Effect === "Allow" && [s.Action].flat().includes(action) && text(s.Resource).includes(on))).map(([id]) => id);
  assert.deepEqual(can("ssm:GetParameter", "/directory"), ["DirectoryRole"]);
  assert.deepEqual(can("kms:Decrypt", "key").toSorted(), ["CarrierRole", "DirectoryRole", "ReaderRole"]);
  assert.deepEqual(can("s3:PutObject", "/directory/answers"), ["DirectoryRole"]);
  assert.deepEqual(can("cognito-idp:AdminCreateUser", "People"), ["DirectoryRole"]);
  assert.deepEqual(can("rds-db:connect", "harbor_app").includes("DirectoryRole"), false);
  assert.equal(t.Resources.Directory.Properties.VpcConfig, undefined);
});

test("only the reader holds the password of a club's current system, and it cannot reach Harbor's database", () => {
  const can = (action, on) => of("AWS::IAM::Role").filter(([id]) => id !== "DeployRole")
    .filter(([, r]) => statements(r).some((s) => s.Effect === "Allow" && [s.Action].flat().includes(action) && text(s.Resource).includes(on))).map(([id]) => id);
  assert.deepEqual(can("ssm:GetParameter", "/connections"), ["ReaderRole", "CarrierRole"]);
  assert.deepEqual(can("ssm:PutParameter", "/connections"), ["ReaderRole"]);
  assert.deepEqual(can("s3:PutObject", "/reading/replies"), ["CarrierRole"]);
  assert.deepEqual(can("s3:PutObject", "/reading/started"), ["CarrierRole"]);
  // In a demo the copies read the invented app by themselves. In any other install only the reader answers.
  assert.deepEqual(can("s3:PutObject", "/reading/answers").toSorted(), ["ApiRole", "ReaderRole", "WorkerRole"]);
  for (const kind of ["HoldsOne", "HoldsMany"]) for (const id of ["ApiRole", "WorkerRole"]) {
    const usual = where(t.Resources[id].Properties.Policies, kind).flatMap((p) => p.PolicyDocument.Statement);
    assert.ok(!usual.some((s) => s.Effect === "Allow" && text(s.Action).includes("PutObject") && text(s.Resource).includes("/reading/answers")), `${id} ${kind}`);
  }
  const own = statements(t.Resources.ReaderRole);
  assert.ok(!text(own).includes("rds-db") && !text(own).includes("/directory"));
  // What it handed over it cannot read again.
  assert.ok(own.filter((s) => [s.Action].flat().includes("s3:GetObject")).every((s) => !text(s.Resource).includes("/incoming")));
  assert.ok(!text(own.filter((s) => text(s.Action).includes("PutObject"))).includes("/jobs"));
});

test("the function that carries requests to a current system reaches nothing else, and has more time than any request", () => {
  const own = statements(t.Resources.CarrierRole);
  for (const other of ["rds-db", "/directory", "PaymentKeys", "/payments", "/incoming", "ssm:Put", "ssm:Delete", "kms:Encrypt"]) assert.ok(!text(own).includes(other), other);
  assert.ok(!t.Resources.Carrier.Properties.Environment.Variables.HARBOR_DB_HOST);
  // The program sends nothing after 20 seconds, and gives the last call 8 more.
  const carry = readFileSync(new URL("../../crates/harbor-server/src/reader/carry.rs", import.meta.url), "utf8");
  const seconds = (name) => Number(carry.match(new RegExp(`const ${name}: Duration = Duration::from_secs\\((\\d+)\\)`))[1]);
  const longest = t.Resources.Carrier.Properties.Timeout;
  assert.ok(seconds("WHOLE") + seconds("EACH") < longest && longest < t.Resources.Errands.Properties.VisibilityTimeout);
  // One slow system takes at most this many at once, and there is room for others beside it.
  const wire = readFileSync(new URL("../../crates/harbor-server/src/connected/wire.rs", import.meta.url), "utf8");
  const most = Number(wire.match(/const AT_ONCE: i32 = (\d+)/)[1]);
  assert.ok(where(t.Resources.CarrierFeed.Properties.ScalingConfig.MaximumConcurrency, "HoldsOne") >= 2 * most);
});

test("an address that never changes is off unless asked for, and is whole when it is", () => {
  assert.equal(t.Parameters.ReaderAddress.Default, "off");
  const only = Object.entries(t.Resources).filter(([, r]) => r.Condition === "HasReaderAddress").map(([id]) => id);
  assert.ok(only.includes("ReaderNat") && only.includes("ReaderIp"));
  const loose = (value) => {
    if (Array.isArray(value)) return value.flatMap(loose);
    if (!value || typeof value !== "object") return [];
    if (value["Fn::If"]?.[0] === "HasReaderAddress") return loose(value["Fn::If"][2]);
    return [...(only.includes(value.Ref ?? value["Fn::GetAtt"]?.[0]) ? [value] : []), ...Object.values(value).flatMap(loose)];
  };
  for (const [id, r] of Object.entries(t.Resources)) if (r.Condition !== "HasReaderAddress") assert.deepEqual(loose(r.Properties), [], id);
  const [cond, on, off] = t.Resources.Reader.Properties.VpcConfig["Fn::If"];
  assert.deepEqual([cond, on.SubnetIds, off], ["HasReaderAddress", [{ Ref: "ReaderInnerSubnet" }], { Ref: "AWS::NoValue" }]);
  // The program learns the address from the stack, so it can only name one that is there.
  for (const id of ["Api", "Worker"]) assert.deepEqual(t.Resources[id].Properties.Environment.Variables.HARBOR_READER_ADDRESS, { "Fn::If": ["HasReaderAddress", { Ref: "ReaderIp" }, ""] });
});

test("only the program that looks after teams reaches the copies of them", () => {
  const reach = Object.entries(t.Resources).filter(([, r]) => r.Type === "AWS::IAM::Role").filter(([, r]) => text(statements(r)).includes("/copies/*")).map(([id]) => id);
  assert.deepEqual(reach, ["KeeperRole"]);
});

test("the firewall limits one address, says so in words, and only counts what a club really sends", () => {
  const wall = (...yes) => where(t.Resources.Wall.Properties, "HasFirewall", ...yes), rules = (...yes) => Object.fromEntries(wall(...yes).Rules.map((r) => [r.Name, r]));
  const own = rules("HoldsOne");
  assert.deepEqual(Object.keys(own), ["one-address", "signing-in", "bad-addresses", "bad-inputs", "common", "sql"]);
  assert.deepEqual([...Object.keys(rules("HoldsMany")).filter((n) => !own[n]), ...Object.keys(rules("HoldsOne", "IsDemo")).filter((n) => !own[n])], ["one-team", "new-visits"]);
  assert.equal(rules("HoldsMany")["one-team"].Statement.RateBasedStatement.Limit, 60000);
  assert.deepEqual([own["one-address"], own["signing-in"]].map((r) => r.Statement.RateBasedStatement.Limit), [60000, 6000]);
  for (const r of [...Object.values(rules("HoldsMany")), ...Object.values(rules("HoldsOne", "IsDemo"))].filter((x) => x.Statement.RateBasedStatement)) {
    const { ResponseCode, CustomResponseBodyKey, ResponseHeaders } = r.Action.Block.CustomResponse;
    assert.deepEqual([ResponseCode, ResponseHeaders], [429, [{ Name: "Retry-After", Value: "120" }]], r.Name);
    const said = JSON.parse(wall().CustomResponseBodies[CustomResponseBodyKey].Content);
    assert.deepEqual([said.type, said.status], ["too_many", 429]);
    assert.match(said.detail, /Try again in a few minutes\.$/);
  }
  const counted = (name) => own[name].Statement.ManagedRuleGroupStatement.RuleActionOverrides.map((o) => (assert.deepEqual(o.ActionToUse, { Count: {} }), o.Name));
  // In a body only the size, HTML, paths and addresses are let through. What asks for AWS's own keys is not.
  assert.deepEqual(counted("common"), ["SizeRestrictions_BODY", "CrossSiteScripting_BODY", "GenericLFI_BODY", "GenericRFI_BODY", "SizeRestrictions_QUERYSTRING", "NoUserAgent_HEADER"]);
  // People search for "50% off -- today" and "Smith or Jones". The words of a search only count, on every page that has one.
  assert.deepEqual(counted("sql").toSorted(), ["SQLiExtendedPatterns_BODY", "SQLiExtendedPatterns_HEADER", "SQLiExtendedPatterns_QUERYARGUMENTS", "SQLi_BODY", "SQLi_COOKIE", "SQLi_QUERYARGUMENTS"]);
});

test("signing in, codes and links count for the smaller limit, and the question every page asks does not", () => {
  const { OrStatement } = where(t.Resources.Wall.Properties, "HasFirewall").Rules.find((r) => r.Name === "signing-in").Statement.RateBasedStatement.ScopeDownStatement;
  const holds = (s, method, path) => s.RegexMatchStatement ? new RegExp(s.RegexMatchStatement.RegexString).test(path)
    : s.AndStatement ? s.AndStatement.Statements.every((x) => holds(x, method, path)) : ("Method" in s.ByteMatchStatement.FieldToMatch ? method : path) === s.ByteMatchStatement.SearchString;
  const counts = (method, path) => OrStatement.Statements.some((s) => holds(s, method, path));
  const app = ["signin", "signing", "developer/mod", "developer/oauth", "hosted/teams/front", "messages/setup"].map((f) => readFileSync(new URL(`../../crates/harbor-server/src/${f}.rs`, import.meta.url), "utf8")).join();
  for (const [method, path] of [["POST", "/v1/session"], ["POST", "/v1/session/begin"], ["POST", "/v1/session/return"], ["GET", "/v1/sign"], ["POST", "/v1/sign/code"], ["POST", "/v1/sign/code/check"], ["POST", "/v1/oauth/token"], ["POST", "/v1/oauth/code"], ["POST", "/v1/hosting/links"], ["POST", "/v1/hosting/codes"], ["POST", "/v1/hosting/session"], ["GET", "/v1/unsubscribe/x"], ["POST", "/v1/method-links/open"]]) {
    assert.ok(counts(method, path), path);
    if (!/unsubscribe|method-links/.test(path)) assert.ok(app.includes(`"${path}"`), `${path} is not an address of Harbor any more`);
  }
  for (const path of ["/v1/session", "/v1/session/options", "/v1/session/profile", "/v1/sign-in/rule", "/v1/desk/floor", "/v1/hosting/session", "/", "/sign-in", "/v1/signatures"]) assert.ok(!counts("GET", path), path);
  // A visitor of the demo who looks around as a member has only the limit for every address.
  for (const path of ["/v1/demo/me", "/v1/demo/me/sign-links", "/v1/demo/me/documents/signed", "/v1/demo/me/card", "/v1/demo/pictures/pool"]) for (const method of ["GET", "POST"]) assert.ok(!counts(method, path), path);
});

test("the firewall's log keeps what was refused or counted, by its own name, and nothing that lets somebody in", () => {
  const { WallLog, WallLogs, Wall } = t.Resources;
  assert.deepEqual([WallLog, WallLogs, Wall].map((r) => r.Condition), ["HasFirewall", "HasFirewall", "HasFirewall"]);
  // AWS takes no other start of the name.
  assert.equal(WallLog.Properties.LogGroupName["Fn::Sub"], "aws-waf-logs-harbor-${Stage}");
  assert.equal(WallLogs.Properties.LoggingFilter.DefaultBehavior, "DROP");
  const hidden = Wall.Properties.DataProtectionConfig.DataProtections;
  assert.ok(hidden.every((h) => h.Action === "SUBSTITUTION" && !h.ExcludeRuleMatchDetails && !h.ExcludeRateBasedDetails));
  assert.deepEqual(hidden.map((h) => h.Field.FieldType), ["SINGLE_HEADER", "QUERY_STRING", "BODY"]);
  const headers = hidden[0].Field.FieldKeys;
  for (const h of ["authorization", "cookie", "x-harbor-key", "x-harbor-link", "x-harbor-pass", "x-harbor-machine", "x-harbor-pair", "x-api-key"]) assert.ok(headers.includes(h), h);
});

test("outside us-east-1 the helper alone looks after the firewall, by this install's own names, on or off", () => {
  const limit = (...yes) => where(t.Resources.Boundary.Properties.PolicyDocument, ...yes);
  const reach = (...yes) => limit(...yes).Statement.filter((s) => [s.Action].flat().some((a) => a.startsWith("wafv2:")));
  assert.deepEqual(reach("HoldsOne"), [], "in us-east-1 CloudFormation makes it");
  const there = reach("HoldsOne", "AwayFromEdge");
  assert.deepEqual(there.flatMap((s) => s.Action), ["wafv2:CreateWebACL", "wafv2:UpdateWebACL", "wafv2:DeleteWebACL", "wafv2:TagResource", "wafv2:ListWebACLs"]);
  for (const s of there) for (const a of [s.Action].flat()) if (a !== "wafv2:ListWebACLs") assert.ok(s.Resource.every((r) => /:us-east-1:\$\{AWS::AccountId\}:global\/(webacl\/harbor-\$\{Stage\}\/|managedruleset\/)/.test(r["Fn::Sub"])), a);
  // No log there, so nothing may be set up for one.
  assert.ok(!/LogDelivery|PutResourcePolicy|aws-waf-logs/.test(text(limit("HoldsOne", "AwayFromEdge"))));
  for (const [id, role] of of("AWS::IAM::Role")) if (!["DeployRole", "HelperRole"].includes(id)) assert.ok(!text(role.Properties.Policies).includes("wafv2:"), id);
  // The firewall is taken away after the roles were changed, so the right does not hang on whether it is on.
  const helper = (...yes) => where(t.Resources.HelperRole.Properties, ...yes).Policies.flatMap((p) => p.PolicyDocument.Statement).filter((s) => [s.Action].flat().some((a) => a.startsWith("wafv2:")));
  assert.deepEqual([helper("HoldsOne"), helper("HoldsOne", "AwayFromEdge")], [[], there]);
});

test("the firewall is the same in every region, and stands before anybody can come in", () => {
  const { AwayWall, Edge, Wall } = t.Resources, there = (...yes) => JSON.parse(where(AwayWall.Properties.Wall, ...yes));
  assert.deepEqual([AwayWall.Condition, AwayWall.Properties.Kind], ["HasFirewallAway", "wall"]);
  for (const kind of [["HoldsOne", "IsForAClub"], ["HoldsOne", "IsDemo"], ["HoldsMany"]]) {
    const { Name, Scope, Tags, ...here } = where(Wall.Properties, ...kind), other = there(...kind);
    assert.deepEqual(other, here, kind.join());
    // AWS would keep a sample of a request, with its address, in the United States.
    assert.ok([other, ...other.Rules].every((r) => r.VisibilityConfig.SampledRequestsEnabled === false), kind.join());
    assert.ok(!JSON.stringify(other).match(/Fn::|"Ref"|\$\{/), "it goes to AWS as it is");
  }
  const attached = (...yes) => where(Edge.Properties.DistributionConfig, ...yes).WebACLId;
  assert.deepEqual([attached(), attached("HasFirewall"), attached("HasFirewallAway")], [undefined, { "Fn::GetAtt": ["Wall", "Arn"] }, { "Fn::GetAtt": ["AwayWall", "Arn"] }]);
  const { HasFirewall, HasFirewallAway, AwayFromEdge } = t.Conditions;
  assert.deepEqual([HasFirewallAway["Fn::And"][0], HasFirewallAway["Fn::And"][1]], [HasFirewall["Fn::And"][0], AwayFromEdge]);
});

test("the limit lets a function look after its own list of staff on every kind of install, and no other", () => {
  const people = "arn:aws:cognito-idp:us-east-1:111122223333:userpool/x", tag = (name) => ({ "aws:ResourceTag/harbor:install": name });
  for (const kind of [["HoldsOne"], ["HoldsMany"], ["HoldsOne", "AwayFromEdge"], ["HoldsMany", "AwayFromEdge"]]) {
    const limit = JSON.parse(text(where(t.Resources.Boundary.Properties.PolicyDocument, ...kind)), (_, v) => (typeof v?.["Fn::Sub"] === "string" ? v["Fn::Sub"].replaceAll("${AWS::Partition}", "aws").replaceAll("${AWS::Region}", "us-east-1").replaceAll("${AWS::AccountId}", "111122223333").replaceAll("${Stage}", "prod") : v));
    for (const action of ["AdminCreateUser", "AdminDisableUser", "AdminEnableUser", "AdminUserGlobalSignOut", "AdminSetUserMFAPreference"]) {
      assert.ok(may(limit, `cognito-idp:${action}`, people, tag("harbor-prod")), `${action} ${kind}`);
      assert.ok(!may(limit, `cognito-idp:${action}`, people, tag("harbor-other")) && !may(limit, `cognito-idp:${action}`, people), `${action} ${kind}`);
    }
  }
});

test("whatever a role is given, the boundary allows", () => {
  const limit = where(t.Resources.Boundary.Properties.PolicyDocument.Statement, "HoldsMany", "HoldsOne", "AwayFromEdge", "IsForAClub", "HasZone").flatMap((s) => [s.Action].flat());
  for (const [id, role] of of("AWS::IAM::Role")) {
    if (id === "DeployRole") continue;
    for (const a of statements(role).filter((s) => s.Effect === "Allow").flatMap((s) => [s.Action].flat())) assert.ok(limit.includes(a), `${id}: ${a}`);
  }
});

test("the sign-in settings are JSON, and hold no secret", () => {
  for (const [id, name] of [["Api", "HARBOR_SIGN_IN"], ["Directory", "HARBOR_PASSWORD_PAGE"]]) {
    const value = t.Resources[id].Properties.Environment.Variables[name]["Fn::If"].find((v) => v["Fn::Sub"])["Fn::Sub"];
    const read = JSON.parse([value].flat()[0].replace(/\$\{[^}]+\}/g, "x"));
    assert.ok(!JSON.stringify(read).includes("secret"));
    assert.ok((read.password ?? read).authorize_url.endsWith("/oauth2/authorize"));
  }
});

test("the worker can take deliveries away, and a clock tells it to look for them", () => {
  const files = statements(t.Resources.WorkerRole).filter((s) => [s.Action].flat().includes("s3:DeleteObject"));
  assert.ok(files.some((s) => JSON.stringify(s.Resource).includes("/incoming/*")));
  assert.ok(files.every((s) => !JSON.stringify(s.Resource).includes("/moves/*")));
  assert.equal(t.Resources.Follow.Properties.Targets[0].Input, '{"job":"follow"}');
});

test("with a boundary from outside, nothing in the stack can change the stack", () => {
  assert.equal(t.Parameters.RolesBoundary.Default, "");
  assert.deepEqual(t.Conditions.UpdatesItself, { "Fn::Equals": [{ Ref: "RolesBoundary" }, ""] });
  for (const id of ["Boundary", "DeployRole"]) assert.equal(t.Resources[id].Condition, "UpdatesItself", id);
  for (const [id, role] of of("AWS::IAM::Role")) {
    if (id === "DeployRole") continue;
    const always = ["HoldsOne", "HoldsMany"].flatMap((kind) => where(role.Properties.Policies, "IsDemo", kind).flatMap((p) => p.PolicyDocument.Statement));
    assert.ok(!always.some((s) => [s.Action].flat().some((a) => /^(cloudformation|iam):/.test(a))), id);
  }
  assert.deepEqual(t.Resources.Updater.Properties.Environment.Variables.DEPLOY_ROLE["Fn::If"][2], "");
  assert.equal(t.Resources.UpdateCheck.Properties.State["Fn::If"][2], "DISABLED");
});

test("the demo is off unless asked for, and leaves nothing of itself in a club's install", () => {
  assert.equal(t.Parameters.Demo.Default, "off");
  // A database that sleeps lets the first person at the door wait.
  assert.equal(t.Parameters.DatabaseMin.Default, "0.5");
  const only = Object.entries(t.Resources).filter(([, r]) => ["IsDemo", "MakesDatabases"].includes(r.Condition)).map(([id]) => id).toSorted();
  assert.deepEqual(t.Conditions.MakesDatabases, { "Fn::Or": [{ "Fn::Equals": [{ Ref: "Demo" }, "on"] }, { "Fn::Equals": [{ Ref: "Hosting" }, "many"] }] });
  assert.deepEqual(only, ["Hosted", "HostedHolding", "HostedLate", "HostedPolicy", "HostedStuck", "Keep", "KeepAllowed", "Keeper", "KeeperFailing", "KeeperFeed", "KeeperLog", "KeeperRole"]);
  assert.deepEqual(named(["HoldsOne", "IsForAClub"], only), []);
  // Turning it on goes through the migration, which refuses a real club before anything else changes.
  assert.deepEqual(t.Resources.Migration.Properties.Demo, { Ref: "Demo" });
  for (const id of ["Api", "Worker", "Keeper"]) assert.equal(t.Resources[id].DependsOn, "Migration", id);
});

test("the narrow limit of a demo counts new copies, and not what a member's pages read", () => {
  const rule = where(t.Resources.Wall.Properties.Rules, "IsDemo").find((r) => r.Name === "new-visits");
  const says = (s, path) => {
    if (s.AndStatement) return s.AndStatement.Statements.every((one) => says(one, path));
    if (s.OrStatement) return s.OrStatement.Statements.some((one) => says(one, path));
    if (s.NotStatement) return !says(s.NotStatement.Statement, path);
    const { PositionalConstraint: how, SearchString: word } = s.ByteMatchStatement;
    assert.ok(["EXACTLY", "STARTS_WITH"].includes(how), how);
    return how === "EXACTLY" ? path === word : path.startsWith(word);
  };
  const counts = (path) => says(rule.Statement.RateBasedStatement.ScopeDownStatement, path);
  for (const path of ["/v1/demo", "/v1/demo/", "/v1/demo/staff", "/v1/demo/member", "/v1/demo/members", "/v1/demo/old-system.zip", "/v1/demo/picturesque"]) assert.ok(counts(path), path);
  for (const path of ["/v1/demo/me", "/v1/demo/me/classes", "/v1/demo/me/bookings/7", "/v1/demo/pictures/pool", "/v1/session", "/"]) assert.ok(!counts(path), path);
  assert.deepEqual(where(t.Resources.Wall.Properties, "HasFirewall", "HoldsOne", "IsDemo").Rules.filter((r) => r.Statement.RateBasedStatement).map((r) => [r.Name, r.Statement.RateBasedStatement.Limit]), [["one-address", 1000], ["signing-in", 6000], ["new-visits", 100]]);
});

test("a demo has nothing that could reach a payment provider", () => {
  const only = Object.entries(t.Resources).filter(([, r]) => r.Condition === "IsForAClub").map(([id]) => id);
  for (const id of ["PaymentKeys", "Payments", "PaymentsHolding", "PaymentsPolicy", "PaymentsStuck", "Teller", "TellerFeed", "TellerLog", "TellerRole"]) assert.ok(only.includes(id), id);
  // Whatever names one of them stands behind the same condition, or the demo could not be made.
  const loose = (value) => {
    if (Array.isArray(value)) return value.flatMap(loose);
    if (!value || typeof value !== "object") return [];
    if (value["Fn::If"]?.[0] === "IsForAClub") return loose(value["Fn::If"][2]);
    const named = value.Ref ?? value["Fn::GetAtt"]?.[0];
    return [...(only.includes(named) ? [named] : []), ...Object.values(value).flatMap(loose)];
  };
  for (const [id, r] of Object.entries(t.Resources)) {
    if (r.Condition === "IsForAClub") continue;
    assert.deepEqual(loose(r.Properties), [], id);
    assert.ok(![r.DependsOn].flat().some((d) => only.includes(d)), id);
  }
  // The copies keep the books of the pretend provider, and they go with the copy.
  const may = (role) => JSON.stringify(t.Resources[role].Properties.Policies.filter((p) => p["Fn::If"]?.[0] === "IsDemo"));
  for (const role of ["ApiRole", "WorkerRole"]) assert.ok(may(role).includes("/payments/demo/*"), role);
  assert.ok(text(statements(t.Resources.KeeperRole)).includes("/payments/demo/*"));
});

test("a zone in the account is enough for an address, and an own certificate still works", () => {
  const { Certificate, Record, RecordV6, Edge } = t.Resources;
  assert.equal(Certificate.Condition, "MakesCertificate");
  assert.deepEqual([Record.Condition, RecordV6.Condition], ["HasZone", "HasZone"]);
  const arn = Edge.Properties.DistributionConfig.ViewerCertificate["Fn::If"][1].AcmCertificateArn;
  assert.deepEqual(arn, { "Fn::If": ["MakesCertificate", { Ref: "Certificate" }, { Ref: "DomainCertificateArn" }] });
  const may = statements(t.Resources.DeployRole).find((s) => s.Action === "route53:ChangeResourceRecordSets");
  assert.ok(may.Condition["ForAllValues:StringLike"]);
});

test("in every kind of install the edge says who calls, on every way to the server", () => {
  const { SayAddress, Edge, Migration, Api } = t.Resources;
  assert.equal(SayAddress.Condition, undefined);
  for (const kind of [["HoldsOne", "IsForAClub"], ["HoldsOne", "IsForAClub", "HasHostname", "HasFirewall"], ["HoldsOne", "IsForAClub", "HasFirewallAway"], ["HoldsOne", "IsDemo", "MakesDatabases"], ["HoldsMany", "MakesDatabases", "HasHostname"]]) {
    const config = where(Edge.Properties.DistributionConfig, ...kind);
    for (const b of [config.DefaultCacheBehavior, ...config.CacheBehaviors]) {
      assert.deepEqual(b.FunctionAssociations, [{ EventType: "viewer-request", FunctionARN: { "Fn::GetAtt": ["SayAddress", "FunctionMetadata.FunctionARN"] } }], `${kind} ${b.PathPattern}`);
    }
  }
  // An update changes the edge, then the database, then the program. Whatever the choices of an install are, nothing
  // the edge waits for may wait for one of the others, so every reference counts here, also one behind a condition.
  assert.ok(Migration.DependsOn.includes("Edge") && Api.DependsOn === "Migration");
  const named = (v) => (Array.isArray(v) ? v.flatMap(named) : v && typeof v === "object" ? [v.Ref, v["Fn::GetAtt"]?.[0], ...Object.values(v).flatMap(named)] : typeof v === "string" ? [...v.matchAll(/\$\{(\w+)[.}]/g)].map((m) => m[1]) : []);
  const before = new Set(), look = ["Edge"];
  for (let id = look.pop(); id; id = look.pop()) {
    if (before.has(id)) continue;
    before.add(id);
    look.push(...[t.Resources[id].DependsOn].flat(), ...named(t.Resources[id].Properties));
    look.splice(0, look.length, ...look.filter((x) => t.Resources[x]));
  }
  assert.ok(before.has("SayAddress") && before.has("Gateway") && !before.has("Migration") && !before.has("Api"), [...before].join(" "));
});

test("Harbor is told the address the edge saw, never one a visitor sent", () => {
  const [code, { EdgeKey }] = t.Resources.SayAddress.Properties.FunctionCode["Fn::Sub"];
  // The program compares it with what it was given, and answers only what comes through this edge.
  assert.deepEqual(EdgeKey, t.Resources.Api.Properties.Environment.Variables.HARBOR_EDGE_KEY);
  assert.deepEqual(EdgeKey, t.Resources.Edge.Properties.DistributionConfig.Origins[0].OriginCustomHeaders[0].HeaderValue);
  assert.deepEqual([...code.matchAll(/\$\{[^}]*\}/g)].map(String), ["${EdgeKey}"]);
  const handler = new Function(`${code.replace("${EdgeKey}", "the key")}; return handler;`)();
  const sent = { viewer: { ip: "192.0.2.7" }, request: { headers: { host: { value: "tidewater.app.example.com" }, "x-harbor-host": { value: "saltmarsh.app.example.com" }, "x-harbor-edge-ran": { value: "a guess", multiValue: [{ value: "a guess" }] }, "x-harbor-address": { value: "10.0.0.1", multiValue: [{ value: "10.0.0.1" }, { value: "10.0.0.2" }] } } } };
  assert.deepEqual(handler(sent).headers["x-harbor-address"], { value: "192.0.2.7" });
  assert.deepEqual(handler(sent).headers["x-harbor-host"], { value: "tidewater.app.example.com" });
  assert.deepEqual(handler(sent).headers["x-harbor-edge-ran"], { value: "the key" });
});

test("a version that is not a release is refused", () => {
  assert.throws(() => build({ version: "latest", program: "x" }), /not a version/);
});

test("only the payments function reads the payment keys, and it cannot reach the database", () => {
  const readers = of("AWS::IAM::Role").filter(([id, role]) => id !== "DeployRole" && statements(role).some((s) => text(s.Resource).includes("PaymentKeys"))).map(([id]) => id);
  assert.deepEqual(readers, ["TellerRole"]);
  assert.equal(t.Resources.Teller.Properties.VpcConfig, undefined);
  assert.ok(!text(statements(t.Resources.TellerRole)).includes("rds-db"));
  assert.ok(!text(statements(t.Resources.DeployRole)).includes("secretsmanager:GetSecretValue"));
  assert.equal(t.Resources.PaymentKeys.Properties.SecretString, "{}");
});

test("the bucket of signed papers refuses to set a day aside, but for the program that deletes a team", () => {
  const ARN = "arn:${AWS::Partition}:iam::${AWS::AccountId}:role/harbor-${Stage}-keeper", action = "s3:BypassGovernanceRetention";
  const locks = (kind) => where(t.Resources.KeptPolicy, kind).Properties.PolicyDocument.Statement.filter((s) => s.Effect === "Deny" && s.Action === action);
  for (const kind of ["HoldsOne", "HoldsMany"]) {
    assert.equal(locks(kind).length, 1, kind);
    assert.equal(locks(kind)[0].Principal, "*");
    assert.match(text(locks(kind)[0].Resource), /-kept-[^/]*\/\*"/, "every paper and every seal");
  }
  assert.equal(locks("HoldsOne")[0].Condition, undefined, "nobody at all where one organization is");
  assert.deepEqual(locks("HoldsMany")[0].Condition, { ArnNotEquals: { "aws:PrincipalArn": { "Fn::Sub": ARN } } });
  assert.deepEqual(t.Resources.KeeperRole.Properties.RoleName, { "Fn::Sub": "harbor-${Stage}-keeper" });
  // The limit of all roles, and the network's way to the storage, name the same one program.
  const allows = [t.Resources.Boundary, t.Resources.BucketDoor].flatMap((r) => where(r, "HoldsMany").Properties.PolicyDocument.Statement).filter((s) => s.Action === action);
  assert.equal(allows.length, 2);
  for (const s of allows) assert.deepEqual(s.Condition, { ArnEquals: { "aws:PrincipalArn": { "Fn::Sub": ARN } } });
  // What refuses it could be taken away by whoever writes the policy of the bucket, so nothing that runs may.
  const all = of("AWS::IAM::Role").filter(([id]) => id !== "DeployRole").flatMap(([, r]) => statements(r)).concat(["HoldsOne", "HoldsMany"].flatMap((k) => where(t.Resources.Boundary, k).Properties.PolicyDocument.Statement));
  for (const a of all.filter((s) => s.Effect === "Allow").flatMap((s) => [s.Action].flat())) assert.ok(!/^(\*|s3:(\*|Put\*|Delete\*|PutBucket.*|DeleteBucketPolicy|PutObject\*|Bypass\*))$/.test(a), a);
});

test("only the courier sends messages to members, and a signed copy cannot be deleted before its day", () => {
  const actions = (id) => statements(t.Resources[`${id}Role`]).filter((s) => s.Effect === "Allow").flatMap((s) => [s.Action].flat().map((a) => [a, text(s.Resource)]));
  // The mailer is only for the codes that somebody asks for at the front door of many teams, and the directory only for invitations to staff.
  for (const [id] of of("AWS::Lambda::Function")) assert.equal(actions(id).some(([a]) => a.startsWith("ses:Send")), ["Courier", "Mailer", "Directory"].includes(id), id);
  // The bucket of signed copies holds each until the day it was stored with, and no role may set that aside.
  const { Kept } = t.Resources;
  assert.equal(Kept.Properties.ObjectLockEnabled, true);
  assert.equal(Kept.Properties.VersioningConfiguration.Status, "Enabled");
  assert.deepEqual([Kept.DeletionPolicy, Kept.UpdateReplacePolicy], ["RetainExceptOnCreate", "Retain"]);
  // Only what throws a whole team away may set a day aside, and only where teams are.
  const inOne = where(t.Resources, "HoldsOne");
  assert.deepEqual(Object.keys(inOne).filter((id) => JSON.stringify(inOne[id]).includes("BypassGovernanceRetention")), ["KeptPolicy"]);
  const may = Object.entries(t.Resources).filter(([, r]) => r.Type === "AWS::IAM::Role" && JSON.stringify(r).includes("BypassGovernanceRetention")).map(([id]) => id);
  assert.deepEqual(may, ["KeeperRole"]);
  assert.match(text(statements(t.Resources.KeeperRole).find((s) => [s.Action].flat().includes("s3:BypassGovernanceRetention")).Resource), /-kept-[^"]*\/kept\/\*/);
  for (const [id] of of("AWS::Lambda::Function")) {
    for (const [a, where] of actions(id)) {
      if (a.startsWith("s3:DeleteObject") && /-kept-|documents\/(\*|signed)/.test(where)) {
        const own = id === "Worker" && /-kept-.*documents\/signed/.test(where);
        assert.ok((own || (id === "Keeper" && /-kept-.*\/kept\/\*/.test(where))) && !where.includes("-files-"), id);
      }
    }
  }
  // Whatever a role is given, the boundary allows too, or it would fail only once it is used.
  const most = t.Resources.Boundary.Properties.PolicyDocument.Statement.flatMap((s) => [s.Action].flat());
  for (const a of ["ses:SendEmail", "sqs:ChangeMessageVisibility", "s3:PutObjectRetention", "s3:DeleteObjectVersion", "s3:ListBucketVersions"]) assert.ok(most.includes(a), a);
});

test("only this install's own bounces reach its courier", () => {
  const rule = t.Resources.MailRule.Properties;
  assert.deepEqual(rule.EventPattern.source, ["aws.ses"]);
  assert.match(text(rule.EventPattern.detail.mail.tags["ses:configuration-set"]), /harbor-\$\{Stage\}/);
  const says = t.Resources.OutgoingPolicy.Properties.PolicyDocument.Statement;
  assert.deepEqual(says.map((s) => s.Principal.Service), ["s3.amazonaws.com", "events.amazonaws.com"]);
  assert.match(text(says[1].Condition), /rule\/harbor-\$\{Stage\}-mail/);
  for (const id of ["Jobs", "Events", "UpdateRequests"]) assert.equal(t.Resources[`${id}Policy`].Properties.PolicyDocument.Statement.length, 1);
});

test("a message that rests until something is due does not ring the alarm about late ones", () => {
  const source = readFileSync(new URL("../../crates/harbor-server/src/aws.rs", import.meta.url), "utf8");
  const [, minutes] = source.match(/const LONGEST_REST: i64 = (\d+) \* 60;/);
  const [late] = watching("ApproximateAgeOfOldestMessage", { "Fn::GetAtt": ["Outgoing", "QueueName"] });
  assert.ok(minutes * 60 + t.Resources.Outgoing.Properties.VisibilityTimeout < late[1].Properties.Threshold);
  const mayStore = text(statements(t.Resources.CourierRole).filter((s) => s.Action === "s3:PutObject").map((s) => s.Resource));
  assert.ok(mayStore.includes("/outgoing/*wake-*.json"), mayStore);
});

test("a question for a payment provider is not picked up again while it is still being asked", () => {
  const longest = t.Resources.Teller.Properties.Timeout;
  assert.ok(longest >= 180, "a member at a card reader is given time");
  assert.ok(t.Resources.Payments.Properties.VisibilityTimeout > longest);
});

test("an install fits its requests to its account by itself, and never fails for it", () => {
  const { Api, Room, RoomCheck, Enough } = t.Resources;
  assert.equal(t.Parameters.RequestsAtOnce.Default, "auto");
  // CloudFormation would stop where the account has no room, so for one organization only the helper sets a limit.
  assert.equal(where(Api.Properties, "HoldsOne").ReservedConcurrentExecutions, undefined);
  assert.equal(where(Api.Properties, "HoldsMany").ReservedConcurrentExecutions, 60);
  assert.deepEqual(where(Api.Properties, "HoldsMany", "LimitsRequests").ReservedConcurrentExecutions, { Ref: "RequestsAtOnce" });
  assert.ok(Room.DependsOn.includes("Api"));
  assert.ok(Room.Properties.Version, "looked at again with each release");
  // The clock says the same as the stack.
  const [said, more] = RoomCheck.Properties.Targets[0].Input["Fn::Sub"];
  const read = JSON.parse(said), known = Object.keys(more);
  for (const [key, value] of Object.entries(read)) {
    const name = value.match(/^\$\{(\w+)\}$/)[1];
    assert.deepEqual(known.includes(name) ? more[name] : { Ref: name }, Room.Properties[key], key);
  }
  assert.deepEqual(Object.keys(read).toSorted(), Object.keys(Room.Properties).filter((k) => !["Kind", "Version", "ServiceToken", "ServiceTimeout"].includes(k)).toSorted());
  // With many teams the account is asked before there is a database, so the helper cannot wait for one.
  assert.equal(Enough.Condition, undefined, "the database waits for it in every install");
  for (const id of ["Helper", "HelperRole", "HelperLog", "Enough"]) assert.ok(!JSON.stringify(t.Resources[id]).includes('["Database",'), id);
});

/** What a value names: with whatever stands behind a condition, or only what holds in every install. */
function namesIn(value, always) {
  if (Array.isArray(value)) return value.flatMap((v) => namesIn(v, always));
  if (!value || typeof value !== "object") return [];
  if (always && value["Fn::If"]) return [];
  const inText = [value["Fn::Sub"]].flat().filter((v) => typeof v === "string").flatMap((v) => [...v.matchAll(/\$\{(\w+)/g)].map((m) => m[1]));
  return [value.Ref, value["Fn::GetAtt"]?.[0], ...inText, ...Object.values(value).flatMap((v) => namesIn(v, always))].filter((n) => t.Resources[n]);
}
const follow = (id, next) => { const seen = new Set(), look = [id]; while (look.length) for (const n of next(look.pop())) if (!seen.has(n)) { seen.add(n); look.push(n); } return seen; };

test("what an install is made with is compared before anything else of it is touched", () => {
  const { Enough } = t.Resources;
  for (const name of ["Stage", "AccountInNames", "Hosting", "RestoreFromSnapshot"]) assert.deepEqual(Enough.Properties[name], { Ref: name });
  // The check runs on these, so they alone come before it. None holds anything.
  const before = follow("Enough", (id) => [...[t.Resources[id].DependsOn ?? []].flat(), ...namesIn(t.Resources[id].Properties)]);
  assert.deepEqual([...before].toSorted(), ["Boundary", "Helper", "HelperLog", "HelperRole"]);
  // Everything else waits for it, in every kind of install: by way of a thing that is not in all of them would not do.
  for (const id of Object.keys(t.Resources)) {
    if (id === "Enough" || before.has(id)) continue;
    const waitsFor = follow(id, (at) => (at !== id && t.Resources[at].Condition ? [] : [...[t.Resources[at].DependsOn ?? []].flat(), ...namesIn(t.Resources[at].Properties, true)]));
    assert.ok(waitsFor.has("Enough"), `${id} does not wait for the check`);
  }
});

test("the check can tell an update from its way back, and asks for no right that a pipeline would have to give", () => {
  const asks = (...yes) => where(t.Resources.HelperRole.Properties.Policies, ...yes).flatMap((p) => p.PolicyDocument.Statement).filter((s) => [s.Action].flat().includes("cloudformation:DescribeStacks"));
  assert.deepEqual(asks("UpdatesItself").map((s) => s.Resource), [[{ Ref: "AWS::StackId" }]]);
  assert.deepEqual(asks(), []);
});

test("another AdminEmail takes nobody's sign-in away", () => {
  const { FirstAdmin, Alerts } = t.Resources;
  assert.deepEqual(FirstAdmin.Properties.Username, { Ref: "AdminEmail" }, "AWS makes another account for another address");
  assert.equal(FirstAdmin.UpdateReplacePolicy, "Retain", "and leaves the one before");
  assert.deepEqual(Alerts.Properties.Subscription[0].Endpoint, { Ref: "AdminEmail" });
});

test("the helper may limit the web function and no other", () => {
  const set = statements(t.Resources.HelperRole).filter((s) => [s.Action].flat().some((a) => /Concurrency$/.test(a)));
  assert.ok(set.length);
  for (const s of set) assert.deepEqual([s.Resource].flat(), [{ "Fn::Sub": "arn:${AWS::Partition}:lambda:${AWS::Region}:${AWS::AccountId}:function:harbor-${Stage}-api" }]);
});

test("a page waits seconds for a full database, and longer only for one that may be asleep", () => {
  const patience = (...yes) => Number(where(t.Resources.Api.Properties, ...yes).Environment.Variables.HARBOR_PATIENCE);
  assert.equal(patience("HoldsOne"), 4);
  assert.equal(patience("HoldsMany"), 4);
  assert.ok(patience("Sleeps") > 15 && patience("Sleeps") < t.Resources.Api.Properties.Timeout);
});

test("a server with many teams has a database that allows its connections", () => {
  const small = t.Rules.ManyTeamsNeed.Assertions.find((a) => JSON.stringify(a.Assert).includes("DatabaseMax")).Assert["Fn::Not"][0]["Fn::Contains"];
  assert.deepEqual(small, [["1", "2", "3", "4", "5", "6", "7"], { Ref: "DatabaseMax" }]);
  assert.ok(t.Parameters.DatabaseMax.Default >= 8);
});

/** The alarms about one metric of one thing. */
const watching = (name, of) => Object.entries(t.Resources).filter(([, r]) => r.Type === "AWS::CloudWatch::Alarm" && r.Properties.MetricName === name && JSON.stringify(r.Properties.Dimensions[0].Value) === JSON.stringify(of));

test("every function and every queue has its alarms, wherever it is installed", () => {
  for (const [id, f] of of("AWS::Lambda::Function")) {
    const [found, ...more] = watching("Errors", { Ref: id });
    assert.ok(found && !more.length, `${id} has no alarm. Give it a line in FUNCTIONS in infra/lib/alarms.mjs, and one in docs/alarms.md.`);
    assert.equal(found[1].Condition, f.Condition, id);
    assert.ok(found[1].Properties.Threshold > 1, `${id} calls for one failure`);
  }
  const holding = new Set(of("AWS::SQS::Queue").map(([, q]) => q.Properties.RedrivePolicy?.deadLetterTargetArn["Fn::GetAtt"][0]).filter(Boolean));
  for (const [id, q] of of("AWS::SQS::Queue")) {
    const name = { "Fn::GetAtt": [id, "QueueName"] };
    const [found] = watching(holding.has(id) ? "ApproximateNumberOfMessagesVisible" : "ApproximateAgeOfOldestMessage", name);
    assert.ok(found, `${id} has no alarm. Give it a line in QUEUES in infra/lib/alarms.mjs.`);
    assert.equal(found[1].Condition, q.Condition, id);
    // Work that is still being done is not late.
    if (!holding.has(id)) assert.ok(found[1].Properties.Threshold > q.Properties.VisibilityTimeout, id);
  }
});

test("an alarm says what to do and leads to its place in the docs, and an install that sleeps sends none", () => {
  const page = readFileSync(new URL("../../docs/alarms.md", import.meta.url), "utf8");
  const places = new Set([...page.matchAll(/^#+ (.+)$/gm)].map(([, h]) => h.toLowerCase().replace(/[^a-z0-9 -]/g, "").replaceAll(" ", "-")));
  const linked = new Set();
  for (const [id, a] of of("AWS::CloudWatch::Alarm")) {
    const { AlarmDescription: says, TreatMissingData, AlarmActions } = a.Properties;
    const at = says.match(/^[A-Z].+\. https:\/\/harborforclubs\.com\/docs\/alarms\/#([a-z-]+)$/)?.[1];
    assert.ok(places.has(at), `${id}: ${says}`);
    linked.add(at);
    assert.ok(says.length <= 1024, id);
    assert.equal(TreatMissingData, "notBreaching", id);
    assert.deepEqual(AlarmActions, [{ Ref: "Alerts" }], id);
    // AWS looks back a day at most, or seven when a period is an hour or more.
    const each = a.Properties.Period ?? a.Properties.Metrics.find((m) => m.MetricStat).MetricStat.Period;
    assert.ok(each * a.Properties.EvaluationPeriods <= (each < 3600 ? 86_400 : 604_800), id);
  }
  // What the docs explain is there, apart from the parts about the emails themselves.
  const explained = [...page.split("## The alarms")[1].split(/^## /m)[0].matchAll(/^### (.+)$/gm)].map(([, h]) => h.toLowerCase().replaceAll(" ", "-"));
  assert.deepEqual(explained.toSorted(), [...linked].toSorted());
});

test("only failing requests take an update back", () => {
  assert.deepEqual(t.Outputs.FailingAlarm.Value, { "Fn::GetAtt": ["Failing", "Arn"] });
  const { Metrics: [sum, ...parts], Threshold, DatapointsToAlarm, EvaluationPeriods } = t.Resources.Failing.Properties;
  assert.deepEqual([Threshold, DatapointsToAlarm, EvaluationPeriods], [5, 2, 2]);
  assert.deepEqual(Object.fromEntries(parts.map((p) => [p.Id, p.MetricStat.Metric.MetricName])), { failed: "5xx", away: "Throttles", broke: "Errors", own: "failed", there: "not_here" });
  assert.ok(parts.every((p) => p.MetricStat.Stat === "Sum" && p.MetricStat.Period === 60 && !p.ReturnData));
  for (const id of ["away", "broke"]) assert.deepEqual(parts.find((p) => p.Id === id).MetricStat.Metric.Dimensions, [{ Name: "FunctionName", Value: { Ref: "Api" } }]);

  // One minute, worked out as CloudWatch does. MAX of several lines is the highest of them, and what is missing is 0.
  const [, one, less, also, other, more] = sum.Expression.match(/^MAX\(\[(\w+) - (\w+) - (\w+), (\w+) \+ (\w+)\]\)$/);
  const minute = (n) => Math.max((n[one] ?? 0) - (n[less] ?? 0) - (n[also] ?? 0), (n[other] ?? 0) + (n[more] ?? 0));
  // Nobody has measured yet whether the gateway counts a request that Lambda turned away, so both have to be right.
  for (const counts of [true, false]) {
    const after = ({ away = 0, broke = 0, own = 0, there = 0 }) => minute({ failed: broke + own + there + (counts ? away : 0), ...(away && { away }), ...(there && { there }), ...(broke && { broke }), ...(own && { own }) });
    assert.equal(after({}), 0, "neither");
    assert.equal(after({ away: 900 }), 0, "only requests turned away");
    assert.equal(after({ there: 900 }), 0, "only a current system that is not there");
    assert.equal(after({ there: 900, own: 6 }), 6, "that, and failures of its own");
    assert.equal(after({ own: 6 }), 6, "only answers of its own that say so");
    assert.equal(after({ broke: 4, own: 2 }), 6, "only failures, of both kinds");
    assert.equal(after({ away: 900, broke: 4, own: 2 }), 6, "both");
    assert.ok(after({ away: 900, own: 4 }) < Threshold, "both, and too few failures");
  }
  // What the gateway alone sees, such as a function it may not call.
  assert.equal(minute({ failed: 6 }), 6);
  assert.equal(minute({ away: 6 }), 0);
});

test("one mail says that an alarm is over, and an update sends none about the others", () => {
  const { FineAgain, AlertsPolicy } = t.Resources;
  assert.ok(of("AWS::CloudWatch::Alarm").every(([, a]) => !a.Properties.OKActions));
  assert.deepEqual(FineAgain.Properties.EventPattern.detail, { state: { value: ["OK"] }, previousState: { value: ["ALARM"] } });
  assert.deepEqual(AlertsPolicy.Properties.PolicyDocument.Statement.map((s) => s.Principal.Service), ["cloudwatch.amazonaws.com", "events.amazonaws.com"]);
  assert.ok(AlertsPolicy.Properties.PolicyDocument.Statement.every((s) => s.Condition && s.Action === "sns:Publish"));
});

test("every statement about who may write to a topic has a name of its own, or AWS refuses the topic", () => {
  const policies = of("AWS::SNS::TopicPolicy");
  assert.ok(policies.length);
  for (const [id, p] of policies) {
    const names = p.Properties.PolicyDocument.Statement.map((s) => s.Sid);
    assert.ok(names.every(Boolean) && new Set(names).size === names.length, id);
  }
});

test("a failure of the billing work calls for itself, and not a second time with the rest", () => {
  const filters = of("AWS::Logs::MetricFilter").map(([, f]) => [f.Properties.MetricTransformations[0].MetricName, f.Properties.FilterPattern]);
  assert.ok(filters.some(([name, says]) => name === "billing_work" && says === '{ $.fields.alarm = "billing_work" }'));
  for (const [, says] of filters.filter(([name]) => name === "alarms")) assert.ok(says.includes('$.fields.alarm != "billing_work"'));
  assert.equal(t.Resources.BillingWork.Properties.MetricName, "billing_work");
  assert.equal(t.Resources.BillingWork.Condition, undefined);
});

test("the dashboard is one that AWS charges nothing for, and shows only what an install has", () => {
  const { DashboardBody } = t.Resources.Dashboard.Properties;
  for (const [kind, raw] of Object.entries({ many: DashboardBody["Fn::If"][1], one: DashboardBody["Fn::If"][2] })) {
    // A number stays a number, and every name is one of the template.
    const filled = raw["Fn::Sub"].replace(/\$\{([\w:]+)\}/g, (_, name) => { assert.ok(name.startsWith("AWS::") || t.Parameters[name] || t.Resources[name], name); return name.startsWith("Database") && name !== "Database" ? "8" : "x"; });
    const { widgets } = JSON.parse(filled), lines = widgets.flatMap((w) => w.properties.metrics);
    assert.ok(lines.length > 20 && lines.length <= 50, `${kind}: ${lines.length} numbers, and more than 50 cost $3 a month`);
    assert.equal(raw["Fn::Sub"].includes("-keeper"), kind === "many");
    for (const w of widgets) assert.ok(w.x + w.width <= 24 && w.properties.title && w.properties.region);
  }
});

test("the docs name the number of alarms and rules, and no price of AWS", () => {
  const read = (file) => readFileSync(new URL(`../../docs/${file}`, import.meta.url), "utf8");
  const count = (...kinds) => {
    const all = of("AWS::CloudWatch::Alarm").filter(([, a]) => !a.Condition || kinds.includes(a.Condition));
    return [all.length, all.reduce((n, [, a]) => n + (a.Properties.Metrics?.filter((m) => m.MetricStat).length ?? 1), 0)];
  };
  const [alarms, numbers] = count("IsForAClub", "RunsByTheClock"), costs = read("costs.md");
  assert.ok(costs.includes(`| ${alarms} alarms, [Amazon CloudWatch]`) && costs.includes(`They look at ${numbers} |`), `${alarms} alarms on ${numbers} numbers`);
  const rules = (...yes) => where(t.Resources.Wall.Properties, "HasFirewall", ...yes).Rules.length;
  assert.ok(costs.includes(`with its ${rules("HoldsOne")} rules`) && read("demo.md").includes(`with its ${rules("HoldsOne", "IsDemo")} rules`));
  // Prices differ by region and change, so these pages link to AWS's own.
  for (const file of ["costs.md", "demo.md", "install.md", "start/what-harbor-does.md"]) assert.doesNotMatch(read(file), /\$\d/, file);
  const [inDemo, seen] = count("MakesDatabases"), demo = read("demo.md");
  assert.ok(demo.includes(`| ${inDemo} alarms, [Amazon CloudWatch]`) && demo.includes(`They look at ${seen} |`), `${inDemo} alarms on ${seen} numbers`);
});
