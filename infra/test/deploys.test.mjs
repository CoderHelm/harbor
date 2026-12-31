import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { build } from "../build.mjs";
import { file, written } from "../deploys/build.mjs";
import { deploys, STAGES } from "../lib/deploys.mjs";
import { may as allowed } from "../lib/may.mjs";
import { mayDeploy, toDeploy, toRun } from "../lib/needs.mjs";

const ACCOUNT = "111122223333";
const usual = {
  "AWS::Partition": "aws", "AWS::AccountId": ACCOUNT, "AWS::Region": "us-east-1", Owner: "CoderHelm@272026698", Repository: "harbor@1506397005", MakeProvider: "no", Releases: "yes", Making: "none", Zone: "Z0EXAMPLE", SiteDistribution: "E2EXAMPLE", SiteHeaders: "11111111-2222-3333-4444-555555555555",
  DemoHost: "demo.example.com", DemoGateway: "demogate01", DemoSecret: `arn:aws:secretsmanager:us-east-1:${ACCOUNT}:secret:rds!cluster-demo-abc`,
  HostedHost: "app.example.com", HostedGateway: "hostgate01", HostedSecret: `arn:aws:secretsmanager:us-east-1:${ACCOUNT}:secret:rds!cluster-hosted-abc`,
};

/** The template as CloudFormation would fill it in. */
function filled(given = {}, from = deploys()) {
  const values = { ...usual, ...given }, known = {};
  const is = (c) => (known[c] ??= read(from.Conditions[c]));
  function read(v) {
    if (Array.isArray(v)) return v.map(read).filter((x) => x !== undefined);
    if (!v || typeof v !== "object") return v;
    const [[k, a]] = Object.entries(v).length ? Object.entries(v) : [[]];
    if (k === "Ref") return a === "AWS::NoValue" ? undefined : values[a] ?? (from.Resources[a] ? arnOf(a) : assert.fail(`nothing is called ${a}`));
    if (k === "Fn::Sub") return a.replace(/\$\{([^}]+)\}/g, (_, n) => values[n] ?? assert.fail(`nothing is called ${n}`));
    if (k === "Fn::If") return is(a[0]) ? read(a[1]) : read(a[2]);
    if (k === "Fn::Equals") return read(a[0]) === read(a[1]);
    if (k === "Fn::Not") return !read(a[0]);
    if (k === "Fn::GetAtt") return arnOf(a[0]);
    return Object.fromEntries(Object.entries(v).map(([n, x]) => [n, read(x)]).filter(([, x]) => x !== undefined));
  }
  const arnOf = (id) => {
    const p = from.Resources[id].Properties;
    return p.ManagedPolicyName ? `arn:aws:iam::${ACCOUNT}:policy${p.Path}${p.ManagedPolicyName}` : `arn:aws:iam::${ACCOUNT}:role${p.Path}${p.RoleName}`;
  };
  return Object.fromEntries(Object.entries(from.Resources).filter(([, r]) => !r.Condition || is(r.Condition)).map(([id, r]) => [id, read(r.Properties)]));
}

const list = (v) => [v].flat();
const may = (document, action, resource = "*", has = {}) => allowed(document, action, resource, { "aws:ResourceAccount": ACCOUNT, ...has });
const own = (role) => role.Policies[0].PolicyDocument;
const services = (r) => STAGES.map((stage) => ({ stage, name: `harbor-${stage}`, id: stage === "demo" ? "Demo" : "Hosted" })).map((s) => {
  const limit = r[`${s.id}Limit`].PolicyDocument;
  return { ...s, parts: r[`${s.id}Parts`].PolicyDocument, can: (...ask) => may(limit, ...ask) };
});
const at = (service, rest) => `arn:aws:${service}:us-east-1:${ACCOUNT}:${rest}`;
const tag = (name) => ({ "aws:ResourceTag/harbor:install": name });
const request = (name) => ({ "aws:RequestTag/harbor:install": name });

/** Everything wrong with a template of roles. The last tests plant each fault and look for it here. */
function faults(from) {
  const found = [], r = filled({}, from), making = STAGES.map((Making) => filled({ Making }, from));
  const GITHUB = "token.actions.githubusercontent.com";
  for (const [id, stage] of [["Website", "website"], ["Demo", "demo"], ["Hosted", "hosted"], ["Publisher", "releases"]]) {
    const [s, ...more] = r[id].AssumeRolePolicyDocument.Statement;
    const wanted = { StringEquals: { [`${GITHUB}:aud`]: "sts.amazonaws.com", [`${GITHUB}:sub`]: `repo:CoderHelm@272026698/harbor@1506397005:environment:${stage}` } };
    if (more.length || JSON.stringify(s.Condition) !== JSON.stringify(wanted) || s.Principal.Federated !== `arn:aws:iam::${ACCOUNT}:oidc-provider/${GITHUB}`) found.push(`trust of ${id}`);
  }
  for (const p of ["Owner", "Repository"]) if (["*", "a*", "a/b", ""].some((v) => new RegExp(from.Parameters[p].AllowedPattern).test(v))) found.push(`${p} takes a wildcard`);
  for (const id of ["DemoService", "HostedService"]) if (r[id].PermissionsBoundary !== `arn:aws:iam::${ACCOUNT}:policy/harbor-deploys/harbor-deploys-${id.slice(0, -7).toLowerCase()}-service-limit` || r[id].Policies || String(r[id].ManagedPolicyArns) !== r[id].PermissionsBoundary) found.push(`${id} has no limit`);

  // A name says harbor-, or the thing has an id. What has an id needs the tag, or is one that was filled in.
  const ids = Object.entries(usual).filter(([k]) => /Gateway|Secret|Zone|Distribution|Headers|Host/.test(k)).map(([, v]) => v);
  const theirs = /default|harborforclubs-releases|managedruleset|security-group-rule|route53:::change|harbor-|aws-service-role/;
  const looks = /^(ec2:(Describe\*|\w*NetworkInterfaces?|\w*PrivateIpAddresses)|rds:Describe\*|logs:Describe\*|cloudwatch:DescribeAlarms|lambda:GetAccountSettings|cognito-idp:(DescribeUserPoolDomain|ListUserPools)|logs:(Create|Get|List|Update)LogDeliver(y|ies)|cloudfront:(CreateFunction|CreateCachePolicy|GetCachePolicy\*|GetOriginAccessControl|GetResponseHeadersPolicy)|cloudformation:GetTemplateSummary)$/;
  const documents = Object.entries(r).flatMap(([id, x]) => (x.PolicyDocument ? [[id, x.PolicyDocument]] : (x.Policies ?? []).map((p) => [id, p.PolicyDocument])));
  for (const [id, document] of documents) for (const s of document.Statement.filter((x) => x.Effect === "Allow")) {
    const tied = Object.entries(s.Condition ?? {}).some(([op, keys]) => ["StringEquals", "ArnLike"].includes(op) && Object.entries(keys).some(([k, v]) => /Tag\/harbor:install$|FunctionArn$|ViaService$/.test(k) && list(v).every((x) => x.includes("harbor-") || x.startsWith("ssm."))));
    // AWS lets nobody narrow these to one log. Only a call that a service makes for the role passes, not one of its own.
    const byService = s.Condition?.Bool?.["aws:ViaAWSService"] === "true" && list(s.Action).every((a) => /^logs:(DeleteLogDelivery|PutResourcePolicy)$/.test(a));
    for (const resource of list(s.Resource)) {
      const named = theirs.test(resource) || ids.some((i) => resource.includes(i)) || /rds-db:.*dbuser:\*\/harbor_/.test(resource);
      if (!named && !tied && !byService && !(resource === "*" && list(s.Action).every((a) => looks.test(a)))) found.push(`${id} reaches ${resource} with ${list(s.Action).join(" ")}`);
    }
  }
  // A role is made only with the limit for parts.
  for (const [i, set] of [r, ...making].entries()) for (const s of services(set)) for (const action of ["iam:CreateRole", "iam:PutRolePolicy", "iam:PutRolePermissionsBoundary", "iam:UpdateAssumeRolePolicy"]) {
    const role = `arn:aws:iam::${ACCOUNT}:role/${s.name}-api`, boundary = `arn:aws:iam::${ACCOUNT}:policy/harbor-deploys/harbor-deploys-${s.stage}-parts-limit`;
    if (!s.can(action, role, { "iam:PermissionsBoundary": boundary })) found.push(`${s.name} cannot ${action} (${i})`);
    if (s.can(action, role) || s.can(action, role, { "iam:PermissionsBoundary": `${boundary}-other` })) found.push(`${s.name} can ${action} without the limit`);
  }
  return found;
}

test("template.yaml is what the code writes", () => {
  assert.equal(readFileSync(file, "utf8").replaceAll("\r\n", "\n"), written(), "Run node infra/deploys/build.mjs. An administrator has to apply the change.");
});

test("the trust has no wildcard, every reach is Harbor's, and no role goes without its limit", () => assert.deepEqual(faults(deploys()), []));

test("each of those faults is found when it is there", () => {
  const plant = (change) => { const t = structuredClone(deploys()); change(t.Resources, t); return faults(t); };
  const sub = "token.actions.githubusercontent.com:sub", statements = (r) => r.Properties.Policies[0].PolicyDocument.Statement;
  assert.ok(plant((r) => { r.Demo.Properties.AssumeRolePolicyDocument.Statement[0].Condition = { StringLike: { [sub]: "repo:CoderHelm@272026698/harbor@1506397005:*" } }; }).includes("trust of Demo"));
  assert.ok(plant((r) => { r.Hosted.Properties.AssumeRolePolicyDocument.Statement[0].Condition.StringEquals[sub] = { "Fn::Sub": "repo:${Owner}/${Repository}:environment:demo" }; }).includes("trust of Hosted"));
  assert.ok(plant((r) => { delete r.Website.Properties.AssumeRolePolicyDocument.Statement[0].Condition; }).includes("trust of Website"));
  assert.ok(plant((_, t) => { t.Parameters.Owner.AllowedPattern = ".*"; }).includes("Owner takes a wildcard"));
  assert.match(plant((r) => r.DemoLimit.Properties.PolicyDocument.Statement.push({ Effect: "Allow", Action: "s3:GetObject", Resource: "arn:aws:s3:::other-*" })).join(), /DemoLimit reaches arn:aws:s3:::other/);
  assert.match(plant((r) => statements(r.Website).push({ Effect: "Allow", Action: "s3:*", Resource: "*" })).join(), /Website reaches \*/);
  assert.ok(plant((r) => { delete r.HostedService.Properties.PermissionsBoundary; }).includes("HostedService has no limit"));
  assert.ok(plant((r) => { delete r.DemoLimit.Properties.PolicyDocument.Statement.find((s) => list(s.Action).includes("iam:CreateRole")).Condition; }).includes("harbor-demo can iam:CreateRole without the limit"));
});

test("a service role reaches nothing of another product, or of the other stack", () => {
  for (const r of [filled(), filled({ Making: "demo" }), filled({ Making: "hosted" })]) for (const s of services(r)) {
    for (const other of ["shop", s.name === "harbor-demo" ? "harbor-hosted" : "harbor-demo", "harbor-site"]) {
      for (const [action, resource, has] of [
        ["lambda:UpdateFunctionCode", at("lambda", `function:${other}-api`)], ["rds:DeleteDBCluster", at("rds", `cluster:${other}`)], ["s3:PutBucketPolicy", `arn:aws:s3:::${other}-files-x`], ["s3:GetObject", `arn:aws:s3:::${other}-files-x/a`],
        ["sqs:DeleteQueue", at("sqs", `${other}-jobs`)], ["ec2:DeleteVpc", at("ec2", "vpc/vpc-1"), tag(other)], ["ec2:DeleteVpc", at("ec2", "vpc/vpc-1")], ["cognito-idp:DeleteUserPool", at("cognito-idp", "userpool/x"), tag(other)],
        ["cloudfront:UpdateDistribution", `arn:aws:cloudfront::${ACCOUNT}:distribution/E9`, tag(other)], ["acm:DeleteCertificate", at("acm", "certificate/x"), tag(other)], ["iam:DeleteRole", `arn:aws:iam::${ACCOUNT}:role/${other}-api`],
        ["iam:PassRole", `arn:aws:iam::${ACCOUNT}:role/${other}-api`, { "iam:PassedToService": "lambda.amazonaws.com" }], ["lambda:UpdateEventSourceMapping", at("lambda", "event-source-mapping:x"), { "lambda:FunctionArn": at("lambda", `function:${other}-api`) }],
        ["ec2:CreateTags", at("ec2", "vpc/vpc-1"), request(s.name)], ["ec2:CreateSubnet", at("ec2", "vpc/vpc-1"), request(s.name)], ["wafv2:DeleteWebACL", at("wafv2", `global/webacl/${other}/x`)],
        ["route53:ChangeResourceRecordSets", "arn:aws:route53:::hostedzone/Z0EXAMPLE", { "route53:ChangeResourceRecordSetsNormalizedRecordNames": ["example.com"] }], ["route53:ChangeResourceRecordSets", "arn:aws:route53:::hostedzone/Z0EXAMPLE"], ["route53:DeleteHostedZone", "arn:aws:route53:::hostedzone/Z0EXAMPLE"],
      ]) assert.equal(s.can(action, resource, has), false, `${s.name}: ${action} ${resource}`);
    }
  }
});

test("nobody reaches people, billing, the organisation or the roles themselves", () => {
  for (const r of [filled(), filled({ Making: "demo" })]) {
    const roles = Object.keys(r).filter((id) => r[id].RoleName);
    for (const s of services(r)) {
      for (const action of ["iam:CreateUser", "iam:CreateAccessKey", "iam:AttachUserPolicy", "iam:CreatePolicyVersion", "iam:DeleteOpenIDConnectProvider", "organizations:LeaveOrganization", "account:CloseAccount", "billing:UpdateBillingPreferences", "budgets:ModifyBudget", "sts:AssumeRole"]) {
        assert.equal(s.can(action), false, action);
        assert.equal(may(s.parts, action), false, action);
      }
      for (const id of roles) for (const action of ["iam:PutRolePolicy", "iam:DeleteRole", "iam:PassRole", "iam:UpdateAssumeRolePolicy", "iam:DeleteRolePermissionsBoundary"]) {
        assert.equal(s.can(action, `arn:aws:iam::${ACCOUNT}:role/harbor-deploys/${r[id].RoleName}`, { "iam:PermissionsBoundary": r[`${s.id}Service`].PermissionsBoundary, "iam:PassedToService": "lambda.amazonaws.com" }), false, `${id} ${action}`);
      }
      // A role inside the stack has no way to more rights at all.
      for (const action of ["iam:PassRole", "iam:CreateRole", "cloudformation:UpdateStack", "cloudformation:CreateChangeSet"]) assert.equal(may(s.parts, action, `arn:aws:iam::${ACCOUNT}:role/${s.name}-api`), false, action);
    }
  }
});

test("GitHub starts only its own stack, always with the service role", () => {
  const r = filled(), making = filled({ Making: "hosted" });
  for (const [id, name, other] of [["Demo", "harbor-demo", "harbor-hosted"], ["Hosted", "harbor-hosted", "harbor-demo"]]) {
    const p = own(r[id]), stack = (n) => at("cloudformation", `stack/${n}/1`);
    const service = `arn:aws:iam::${ACCOUNT}:role/harbor-deploys/harbor-deploys-${id.toLowerCase()}-service`;
    assert.ok(may(p, "cloudformation:UpdateStack", stack(name), { "cloudformation:RoleArn": service }));
    assert.ok(may(p, "cloudformation:CreateChangeSet", stack(name), { "cloudformation:RoleArn": service }));
    assert.ok(may(p, "iam:PassRole", service, { "iam:PassedToService": "cloudformation.amazonaws.com" }));
    for (const [action, on, has] of [
      ["cloudformation:UpdateStack", stack(name)], ["cloudformation:UpdateStack", stack(other), { "cloudformation:RoleArn": service }], ["cloudformation:DeleteStack", stack(name)], ["cloudformation:CreateStack", stack(name), { "cloudformation:RoleArn": service }],
      ["iam:PassRole", service, { "iam:PassedToService": "lambda.amazonaws.com" }], ["iam:PassRole", service.replace("service", "github"), { "iam:PassedToService": "cloudformation.amazonaws.com" }], ["route53:ListHostedZones", "*"], ["lambda:InvokeFunction", at("lambda", `function:${name}-api`)], ["s3:GetObject", `arn:aws:s3:::${name}-files-x/a`],
    ]) assert.equal(may(p, action, on, has), false, `${id}: ${action} ${on}`);
    assert.equal(may(own(making[id]), "cloudformation:CreateStack", stack(name), { "cloudformation:RoleArn": service }), id === "Hosted");
  }
});

test("the website's role stops at the site", () => {
  const p = own(filled().Website);
  assert.ok(may(p, "s3:PutObject", `arn:aws:s3:::harbor-site-${ACCOUNT}/index.html`));
  assert.ok(may(p, "cloudfront:CreateInvalidation", `arn:aws:cloudfront::${ACCOUNT}:distribution/E2EXAMPLE`));
  for (const [action, on] of [["cloudfront:UpdateDistribution", "distribution/E2EXAMPLE"], ["cloudfront:GetOriginAccessControl", "origin-access-control/E1"], ["cloudfront:GetResponseHeadersPolicy", "response-headers-policy/1"], ["cloudfront:GetFunction", "function/harbor-site-router"]]) {
    assert.ok(may(p, action, `arn:aws:cloudfront::${ACCOUNT}:${on}`), action);
  }
  assert.equal(may(p, "cloudfront:UpdateResponseHeadersPolicy", `arn:aws:cloudfront::${ACCOUNT}:response-headers-policy/99999999-2222-3333-4444-555555555555`), false, "the headers of another product");
  for (const action of ["cloudfront:UpdateResponseHeadersPolicy", "cloudfront:UpdateOriginAccessControl", "cloudfront:DeleteResponseHeadersPolicy"]) assert.equal(may(p, action), false, action);
  for (const [action, on] of [["s3:DeleteBucket", `arn:aws:s3:::harbor-site-${ACCOUNT}`], ["s3:PutObject", "arn:aws:s3:::harbor-demo-files-x/a"], ["cloudfront:UpdateDistribution", `arn:aws:cloudfront::${ACCOUNT}:distribution/E9`], ["cloudformation:CreateChangeSet", at("cloudformation", "stack/harbor-demo/1")], ["cloudformation:DeleteStack", at("cloudformation", "stack/harbor-site/1")], ["iam:PassRole", `arn:aws:iam::${ACCOUNT}:role/x`]]) {
    assert.equal(may(p, action, on), false, action);
  }
});

test("whatever the website is made of, its role can change it or the guide says that an administrator does", () => {
  const p = own(filled().Website), cf = (rest) => `arn:aws:cloudfront::${ACCOUNT}:${rest}`, bucket = `arn:aws:s3:::harbor-site-${ACCOUNT}`;
  const can = {
    "AWS::S3::Bucket": ["PutEncryptionConfiguration", "PutBucketOwnershipControls", "PutBucketPublicAccessBlock", "PutBucketVersioning", "PutLifecycleConfiguration"].map((a) => [`s3:${a}`, bucket]),
    "AWS::S3::BucketPolicy": [["s3:PutBucketPolicy", bucket]],
    "AWS::CloudFront::Function": [["cloudfront:UpdateFunction", cf("function/harbor-site-router")], ["cloudfront:PublishFunction", cf("function/harbor-site-router")]],
    "AWS::CloudFront::ResponseHeadersPolicy": [["cloudfront:UpdateResponseHeadersPolicy", cf(`response-headers-policy/${usual.SiteHeaders}`)]],
    "AWS::CloudFront::Distribution": [["cloudfront:UpdateDistribution", cf("distribution/E2EXAMPLE")]],
  };
  // They hardly ever change, and the first two would be made anew.
  const byHand = {
    "AWS::CertificateManager::Certificate": ["certificate", "acm:RequestCertificate"], "AWS::Route53::RecordSetGroup": ["DNS records", "route53:ChangeResourceRecordSets"],
    "AWS::CloudFront::OriginAccessControl": ["origin access control", "cloudfront:UpdateOriginAccessControl"],
  };
  const types = [...readFileSync(new URL("../../site/infra/template.yaml", import.meta.url), "utf8").matchAll(/^    Type: (AWS::\S+)$/gm)].map((m) => m[1]);
  assert.deepEqual([...new Set(types)].sort(), [...Object.keys(can), ...Object.keys(byHand)].sort());
  const missing = Object.entries(can).flatMap(([type, calls]) => calls.filter(([action, on]) => !may(p, action, on)).map(([action]) => `${type}: ${action}`));
  assert.deepEqual(missing, []);
  const said = readFileSync(new URL("../../docs/running/from-github.md", import.meta.url), "utf8").split("## Manual steps")[1].split("\n").find((l) => l.startsWith("- A change to the website's"));
  for (const [type, [word, action]] of Object.entries(byHand)) assert.ok(said.includes(word) && !may(p, action), type);
});

const product = build({ version: "v1.2.3", program: "a".repeat(64) });

const stackFor = (s) => ({ name: s.name, account: ACCOUNT, host: usual[`${s.id}Host`], zone: usual.Zone, gateway: usual[`${s.id}Gateway`], secret: usual[`${s.id}Secret`], boundary: `arn:aws:iam::${ACCOUNT}:policy/harbor-deploys/harbor-deploys-${s.stage}-parts-limit` });

test("the service role can make each kind of thing a new stack holds, and change it in the everyday one", () => {
  const unknown = (type) => assert.fail(`${type} is new. Add what makes it to infra/lib/needs.mjs, and to infra/lib/deploys.mjs when the service role may not.`);
  for (const s of services(filled())) for (const making of [true, false]) {
    const now = making ? services(filled({ Making: s.stage })).find((x) => x.stage === s.stage) : s;
    const asks = toDeploy(product, stackFor(s), { making, many: s.stage === "hosted", unknown });
    assert.ok(asks.length > 50, `${asks.length}`);
    for (const { ask } of asks) assert.ok(now.can(...ask), `${s.name}${making ? ", being made" : ""}: ${ask[0]} ${ask[1] ?? ""}`);
  }
});

test("whatever a function of the product is given, its limit allows", () => {
  for (const s of services(filled({ Making: "none" }))) for (const { type, ask: [action, on, has] } of toRun(product, stackFor(s), s.stage)) {
    assert.ok(!on.includes("${") && on, `${type}: ${on}`);
    assert.ok(may(s.parts, action, on, has), `${s.name} ${type}: ${action} ${on}`);
  }
});

test("only the program that deletes a team may set the day of a signed paper aside", () => {
  for (const s of services(filled())) for (const as of ["keeper", "worker", "api", "migrate", "operator", "team-files", "keeper-2", undefined]) {
    const has = as && { "aws:PrincipalArn": `arn:aws:iam::${ACCOUNT}:role/${s.name}-${as}` };
    assert.equal(may(s.parts, "s3:BypassGovernanceRetention", `arn:aws:s3:::${s.name}-kept-x/kept/team/paper`, has), s.stage === "hosted" && as === "keeper", `${s.name}: ${as}`);
    assert.ok(!may(s.parts, "s3:PutBucketPolicy", `arn:aws:s3:::${s.name}-kept-x`, has) && !may(s.parts, "s3:DeleteBucketPolicy", `arn:aws:s3:::${s.name}-kept-x`, has), `${s.name}: ${as}`);
  }
});

test("the demo sends no email, and hosted sends from its own address only", () => {
  for (const s of services(filled())) for (const [from, sends] of [[usual.HostedHost, s.stage === "hosted"], [usual.DemoHost, false], ["example.org", false]]) {
    assert.equal(may(s.parts, "ses:SendEmail", at("ses", `identity/${from}`)), sends, `${s.name}: ${from}`);
  }
  // How it is sent is set up by the role that changes the stack, for that stack alone, and by nothing that runs in it.
  for (const s of services(filled())) for (const action of ["ses:CreateConfigurationSet", "ses:PutConfigurationSetDeliveryOptions", "ses:UpdateConfigurationSetEventDestination", "ses:DeleteConfigurationSet", "ses:TagResource", "ses:ListTagsForResource"]) {
    const set = (name) => at("ses", `configuration-set/${name}`);
    assert.ok(s.can(action, set(s.name)), `${s.name}: ${action}`);
    assert.ok(!s.can(action, set("other")) && !s.can(action, set(`${s.name}-other`)) && !may(s.parts, action, set(s.name)), `${s.name}: ${action}`);
    assert.ok(!s.can("ses:SendEmail", set(s.name)), s.name);
  }
});

/** An account with these roles in it. `denied` is a GitHub role from before it could look. */
function inAws(r, { denied = false, gateway = "demogate01" } = {}) {
  const calls = [], said = [];
  const aws = async (args) => {
    calls.push(args[1]);
    const of = (name) => args[args.indexOf(name) + 1];
    if (args[1] === "describe-stack-resources") return { StackResources: [{ LogicalResourceId: "Gateway", PhysicalResourceId: gateway }] };
    if (denied) throw new Error("An error occurred (AccessDenied) when calling the GetPolicy operation: User is not authorized");
    if (args[1] === "get-policy") return { Policy: { DefaultVersionId: "v7" } };
    assert.equal(of("--version-id"), "v7");
    return { PolicyVersion: { Document: of("--policy-arn").endsWith("-service-limit") ? r.DemoLimit.PolicyDocument : r.DemoParts.PolicyDocument } };
  };
  return { io: { aws, say: (t) => said.push(t) }, calls, said };
}
const before = (r, template = product, more = {}) => {
  const it = inAws(r, more), policies = `arn:aws:iam::${ACCOUNT}:policy/harbor-deploys/harbor-deploys-demo`;
  const there = more.making ? undefined : { Parameters: [{ ParameterKey: "HostedZone", ParameterValue: usual.Zone }] };
  return Object.assign(mayDeploy(it.io, { role: `arn:aws:iam::${ACCOUNT}:role/harbor-deploys/harbor-deploys-demo-service`, boundary: `${policies}-parts-limit`, template: JSON.stringify(template), host: usual.DemoHost, there, zone: more.making && usual.Zone, region: "us-east-1" }), { it });
};

test("a deploy holds the roles in AWS against the new version, and names each right that is missing", async () => {
  await before(filled());
  await before(filled({ Making: "demo" }), product, { making: true });
  const less = (change) => { const r = filled(); change(r); return r; };
  const without = (document, word) => { for (const s of document.Statement) { s.Resource = list(s.Resource).filter((x) => !x.includes(word)); s.Action = list(s.Action).filter((x) => !x.includes(word)); } };
  // As it was before the dashboard, before a function asked how much it may do at once, and after the gateway was replaced.
  await assert.rejects(before(less((r) => without(r.DemoLimit.PolicyDocument, ":dashboard/"))), /^Error: The roles in AWS lack what this version needs:\n  cloudwatch:PutDashboard, for AWS::CloudWatch::Dashboard\nAn administrator applies .*Nothing was changed\.$/);
  await assert.rejects(before(less((r) => without(r.DemoParts.PolicyDocument, "lambda:GetAccountSettings"))), /  lambda:GetAccountSettings, for \w+/);
  await assert.rejects(before(filled(), product, { gateway: "another001" }), /apigateway:PATCH/);
  // The demo sends no work back, so it needs no right for that.
  await before(less((r) => without(r.DemoParts.PolicyDocument, "sqs:StartMessageMoveTask")));
  // A stack that is not there needs the wider rights.
  await assert.rejects(before(filled(), product, { making: true }), /cognito-idp:CreateUserPool/);
  const old = before(filled(), product, { denied: true });
  await assert.rejects(old, /older than this deploy.*Nothing was changed/);
  const odd = before(filled(), { Resources: { Odd: { Type: "AWS::Odd::Thing" } } });
  await odd;
  assert.match(odd.it.said.join(), /AWS::Odd::Thing is not in/);
});

test("GitHub may read the two limits of its own stack, and no other policy", () => {
  const p = own(filled().Demo), policy = (n) => `arn:aws:iam::${ACCOUNT}:policy/harbor-deploys/harbor-deploys-${n}-limit`;
  for (const action of ["iam:GetPolicy", "iam:GetPolicyVersion"]) {
    for (const mine of ["demo-service", "demo-parts"]) assert.ok(may(p, action, policy(mine)));
    for (const other of [policy("hosted-service"), `arn:aws:iam::${ACCOUNT}:policy/shop`]) assert.equal(may(p, action, other), false);
  }
  assert.equal(may(p, "iam:CreatePolicyVersion", policy("demo-service")), false);
});

/** The longest value each parameter lets in, so that nothing an administrator can fill in makes a policy too long. */
const longest = {
  Zone: `Z${"0".repeat(31)}`, SiteDistribution: `E${"0".repeat(31)}`, DemoGateway: "g".repeat(20), HostedGateway: "g".repeat(20),
  DemoHost: `${"a".repeat(52)}.example.com`, HostedHost: `${"a".repeat(52)}.example.com`,
};

test("every policy fits what AWS takes, for a first install and for an update, with the longest names", () => {
  for (const [name, value] of Object.entries(longest)) {
    const { AllowedPattern, MaxLength } = deploys().Parameters[name];
    assert.match(value, new RegExp(AllowedPattern), name);
    assert.ok(value.length === MaxLength || !new RegExp(AllowedPattern).test(`${value}0`), `${name} may be longer than ${value.length}`);
  }
  // Without room no right can be added. The limit of a service role is also its boundary, and a role has only one, so it cannot be split in two.
  const AWS_TAKES = 6144, LEFT_FREE = 144, bare = (d) => JSON.stringify(d).length;
  for (const [what, given] of [["an update", {}], ["the first install of demo", { Making: "demo", DemoGateway: "", DemoSecret: "" }], ["the first install of hosted", { Making: "hosted", HostedGateway: "", HostedSecret: "" }],
    ["demo before Making is set back", { Making: "demo" }], ["hosted before Making is set back", { Making: "hosted" }]]) {
    for (const [id, x] of Object.entries(filled({ ...longest, ...given }))) {
      if (x.PolicyDocument) assert.ok(bare(x.PolicyDocument) <= AWS_TAKES - LEFT_FREE, `${id} has ${bare(x.PolicyDocument)} characters for ${what}. AWS takes ${AWS_TAKES}, and ${LEFT_FREE} stay free`);
      if (x.Policies) assert.ok(bare(x.Policies[0].PolicyDocument) <= 10240, `${id} has ${bare(x.Policies[0].PolicyDocument)}`);
      if (x.RoleName) assert.ok(x.RoleName.length <= 64);
    }
  }
  // More than this has to go through a bucket.
  assert.ok(written().length < 51_200, `${written().length}`);
});

test("nothing about an account is written down", () => {
  assert.doesNotMatch(written(), /\b\d{12}\b|\bZ[A-Z0-9]{12,}\b|\bE[A-Z0-9]{12,}\b/);
});

test("only the hosted stack may look after teams, and only its own", () => {
  const [demo, hosted] = services(filled()), files = (n) => `arn:aws:iam::${ACCOUNT}:role/${n}-team-files`;
  for (const [action, on, has] of [
    ["sts:AssumeRole", files("harbor-hosted")], ["rds-db:connect", at("rds-db", "dbuser:cluster-x/harbor_team_1")], ["ses:SendEmail", at("ses", "identity/app.example.com")], ["cognito-idp:ListUserPools", "*"],
    ["cognito-idp:CreateUserPool", "*", request("harbor-hosted")], ["cognito-idp:SetUserPoolMfaConfig", at("cognito-idp", "userpool/x"), tag("harbor-hosted")], ["cognito-idp:DeleteUserPool", at("cognito-idp", "userpool/x"), tag("harbor-hosted")],
  ]) {
    assert.ok(may(hosted.parts, action, on, has), action);
    assert.ok(!may(demo.parts, action, on, has), action);
  }
  for (const [action, on, has] of [
    ["sts:AssumeRole", files("harbor-other")], ["sts:AssumeRole", `arn:aws:iam::${ACCOUNT}:role/harbor-hosted-api`], ["ses:SendEmail", at("ses", "identity/example.com")],
    ["cognito-idp:CreateUserPool", "*"], ["cognito-idp:DeleteUserPool", at("cognito-idp", "userpool/x"), tag("shop")], ["cognito-idp:TagResource", at("cognito-idp", "userpool/x"), { ...request("harbor-hosted"), "aws:ResourceTag/aws:cloudformation:stack-name": "shop" }],
  ]) assert.equal(may(hosted.parts, action, on, has), false, action);
});
