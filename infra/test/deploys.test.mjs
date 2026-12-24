import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { build } from "../build.mjs";
import { file, written } from "../deploys/build.mjs";
import { deploys, STAGES } from "../lib/deploys.mjs";
import { where } from "./where.mjs";

const ACCOUNT = "111122223333";
const usual = {
  "AWS::Partition": "aws", "AWS::AccountId": ACCOUNT, "AWS::Region": "us-east-1", Owner: "CoderHelm@272026698", Repository: "harbor@1506397005", MakeProvider: "no", Making: "none", Zone: "Z0EXAMPLE", SiteDistribution: "E2EXAMPLE", SiteHeaders: "11111111-2222-3333-4444-555555555555",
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

const like = (pattern, text) => new RegExp(`^${pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replaceAll("*", ".*").replaceAll("?", ".")}$`).test(text);
const list = (v) => [v].flat();
const holds = {
  StringEquals: (has, want) => has !== undefined && list(has).some((h) => want.includes(h)), StringNotEquals: (has, want) => !list(has).some((h) => want.includes(h)),
  StringLike: (has, want) => has !== undefined && list(has).some((h) => want.some((w) => like(w, h))), "ForAllValues:StringLike": (has, want) => list(has ?? []).every((h) => want.some((w) => like(w, h))),
  Null: (has, want) => String(has === undefined) === want[0],
};
holds.ArnLike = holds.StringLike;
const covers = (s, action, resource, has) => list(s.Action).some((a) => like(a.toLowerCase(), action.toLowerCase())) && list(s.Resource).some((r) => like(r, resource))
  && Object.entries(s.Condition ?? {}).every(([op, keys]) => Object.entries(keys).every(([key, want]) => (holds[op] ?? assert.fail(op))(has[key], list(want))));
/** What AWS answers: a refusal wins, and then something has to allow it. */
const may = (document, action, resource = "*", has = {}) => {
  const found = document.Statement.filter((s) => covers(s, action, resource, { "aws:ResourceAccount": ACCOUNT, ...has }));
  return found.length > 0 && found.every((s) => s.Effect === "Allow");
};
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
  for (const [id, stage] of [["Website", "website"], ["Demo", "demo"], ["Hosted", "hosted"]]) {
    const [s, ...more] = r[id].AssumeRolePolicyDocument.Statement;
    const wanted = { StringEquals: { [`${GITHUB}:aud`]: "sts.amazonaws.com", [`${GITHUB}:sub`]: `repo:CoderHelm@272026698/harbor@1506397005:environment:${stage}` } };
    if (more.length || JSON.stringify(s.Condition) !== JSON.stringify(wanted) || s.Principal.Federated !== `arn:aws:iam::${ACCOUNT}:oidc-provider/${GITHUB}`) found.push(`trust of ${id}`);
  }
  for (const p of ["Owner", "Repository"]) if (["*", "a*", "a/b", ""].some((v) => new RegExp(from.Parameters[p].AllowedPattern).test(v))) found.push(`${p} takes a wildcard`);
  for (const id of ["DemoService", "HostedService"]) if (r[id].PermissionsBoundary !== `arn:aws:iam::${ACCOUNT}:policy/harbor-deploys/harbor-deploys-${id.slice(0, -7).toLowerCase()}-service-limit` || r[id].Policies || String(r[id].ManagedPolicyArns) !== r[id].PermissionsBoundary) found.push(`${id} has no limit`);

  // A name says harbor-, or the thing has an id. What has an id needs the tag, or is one that was filled in.
  const ids = Object.entries(usual).filter(([k]) => /Gateway|Secret|Zone|Distribution|Headers|Host/.test(k)).map(([, v]) => v);
  const theirs = /default|managedruleset|security-group-rule|route53:::change|harbor-|aws-service-role/;
  const looks = /^(ec2:(Describe\*|\w*NetworkInterfaces?|\w*PrivateIpAddresses)|rds:Describe\*|logs:Describe\*|cloudwatch:DescribeAlarms|lambda:GetAccountSettings|cognito-idp:(DescribeUserPoolDomain|ListUserPools)|logs:(Create|Get|List|Update)LogDeliver(y|ies)|cloudfront:(CreateFunction|CreateCachePolicy|GetCachePolicy\*|GetOriginAccessControl|GetResponseHeadersPolicy)|cloudformation:GetTemplateSummary)$/;
  const documents = Object.entries(r).flatMap(([id, x]) => (x.PolicyDocument ? [[id, x.PolicyDocument]] : (x.Policies ?? []).map((p) => [id, p.PolicyDocument])));
  for (const [id, document] of documents) for (const s of document.Statement.filter((x) => x.Effect === "Allow")) {
    const tied = Object.entries(s.Condition ?? {}).some(([op, keys]) => ["StringEquals", "ArnLike"].includes(op) && Object.entries(keys).some(([k, v]) => /Tag\/harbor:install$|FunctionArn$|ViaService$/.test(k) && list(v).every((x) => x.includes("harbor-") || x.startsWith("ssm."))));
    for (const resource of list(s.Resource)) {
      const named = theirs.test(resource) || ids.some((i) => resource.includes(i)) || /rds-db:.*dbuser:\*\/harbor_/.test(resource);
      if (!named && !tied && !(resource === "*" && list(s.Action).every((a) => looks.test(a)))) found.push(`${id} reaches ${resource} with ${list(s.Action).join(" ")}`);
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
const kinds = (type) => Object.entries(product.Resources).filter(([, x]) => x.Type === type);

test("the service role can make each kind of thing a new stack holds, and change it in the everyday one", () => {
  const cf = (rest) => `arn:aws:cloudfront::${ACCOUNT}:${rest}`, role = (n) => `arn:aws:iam::${ACCOUNT}:role/${n}-api`, gate = (rest) => `arn:aws:apigateway:us-east-1::/${rest}`;
  // For each kind: to make it, and to change it. One that is made only with a new stack says so.
  const calls = (n, id) => {
    const limit = { "iam:PermissionsBoundary": `arn:aws:iam::${ACCOUNT}:policy/harbor-deploys/harbor-deploys-${id.toLowerCase()}-parts-limit` };
    const apis = usual[`${id}Gateway`], host = usual[`${id}Host`], group = [at("ec2", "security-group/sg-1"), tag(n)], record = ["route53:ChangeResourceRecordSets", "arn:aws:route53:::hostedzone/Z0EXAMPLE", { "route53:ChangeResourceRecordSetsNormalizedRecordNames": [host, `_x.${host}`] }];
    const queue = at("sqs", `${n}-jobs`), fn = at("lambda", `function:${n}-api`), feed = { "lambda:FunctionArn": fn }, bucket = `arn:aws:s3:::${n}-files-x`, pool = [at("cognito-idp", "userpool/x"), tag(n)], ec2 = (kind) => at("ec2", `${kind}/x-1`);
    const made = (kind, call) => ({ make: [[`ec2:Create${call}`, ec2(kind), request(n)], ["ec2:CreateTags", ec2(kind), { ...request(n), "ec2:CreateAction": `Create${call}` }]], change: [["ec2:CreateTags", ec2(kind), tag(n)]] });
    return {
      "AWS::ApiGatewayV2::Api": { first: true, make: [["apigateway:POST", gate("apis")]], change: [["apigateway:PATCH", gate(`apis/${apis}`)]] },
      "AWS::ApiGatewayV2::Integration": { make: [["apigateway:POST", gate(`apis/${apis}/integrations`)]], change: [["apigateway:PATCH", gate(`apis/${apis}/integrations/i`)]] },
      "AWS::ApiGatewayV2::Route": { make: [["apigateway:POST", gate(`apis/${apis}/routes`)]] }, "AWS::ApiGatewayV2::Stage": { make: [["apigateway:POST", gate(`apis/${apis}/stages`)], ["logs:CreateLogDelivery"]], change: [["apigateway:PATCH", gate(`apis/${apis}/stages/$default`)]] },
      "AWS::CertificateManager::Certificate": { first: true, make: [["acm:RequestCertificate", "*", request(n)], record], change: [["acm:DescribeCertificate", at("acm", "certificate/x"), tag(n)]] },
      "AWS::CloudFront::Distribution": { first: true, make: [["cloudfront:CreateDistribution", "*", request(n)], ["cloudfront:TagResource", cf("distribution/E1"), request(n)]], change: [["cloudfront:UpdateDistribution", cf("distribution/E1"), tag(n)]] },
      "AWS::CloudFront::Function": { make: [["cloudfront:CreateFunction"], ["cloudfront:PublishFunction", cf(`function/${n}-address`)]] }, "AWS::CloudWatch::Alarm": { make: [["cloudwatch:PutMetricAlarm", at("cloudwatch", `alarm:${n}-failing`)]] }, "AWS::CloudWatch::Dashboard": { make: [["cloudwatch:PutDashboard", `arn:aws:cloudwatch::${ACCOUNT}:dashboard/${n}`]] },
      "AWS::Cognito::ManagedLoginBranding": { make: [["cognito-idp:CreateManagedLoginBranding", ...pool]] }, "AWS::Cognito::UserPool": { first: true, make: [["cognito-idp:CreateUserPool", "*", request(n)]], change: [["cognito-idp:UpdateUserPool", ...pool]] },
      "AWS::Cognito::UserPoolClient": { make: [["cognito-idp:CreateUserPoolClient", ...pool]] }, "AWS::Cognito::UserPoolDomain": { make: [["cognito-idp:CreateUserPoolDomain", ...pool], ["cognito-idp:DescribeUserPoolDomain"]] }, "AWS::Cognito::UserPoolUser": { make: [["cognito-idp:AdminCreateUser", ...pool]] },
      "AWS::EC2::RouteTable": made("route-table", "RouteTable"), "AWS::EC2::SecurityGroup": made("security-group", "SecurityGroup"), "AWS::EC2::Subnet": made("subnet", "Subnet"), "AWS::EC2::VPC": made("vpc", "Vpc"), "AWS::EC2::VPCEndpoint": made("vpc-endpoint", "VpcEndpoint"),
      "AWS::EC2::SecurityGroupEgress": { make: [["ec2:AuthorizeSecurityGroupEgress", ...group], ["ec2:AuthorizeSecurityGroupEgress", at("ec2", "security-group-rule/*")]] }, "AWS::EC2::SecurityGroupIngress": { make: [["ec2:AuthorizeSecurityGroupIngress", ...group], ["ec2:AuthorizeSecurityGroupIngress", at("ec2", "security-group-rule/*")]] },
      "AWS::EC2::SubnetRouteTableAssociation": { make: [["ec2:AssociateRouteTable", ec2("subnet"), tag(n)], ["ec2:AssociateRouteTable", ec2("route-table"), tag(n)]] },
      "AWS::Events::EventBus": { make: [["events:CreateEventBus", at("events", `event-bus/${n}`)]] }, "AWS::Events::Rule": { make: [["events:PutRule", at("events", `rule/${n}-tidy`)], ["events:PutTargets", at("events", `rule/${n}-tidy`)]] },
      // Only in a club's own install, which neither of these is.
      "AWS::SecretsManager::Secret": { elsewhere: true },
      // The fixed address for reading another system. It is asked for in a club's own install only.
      ...Object.fromEntries(["InternetGateway", "VPCGatewayAttachment", "EIP", "NatGateway", "Route"].map((kind) => [`AWS::EC2::${kind}`, { elsewhere: true }])),
      // These are only on a server with many teams.
      "AWS::SES::EmailIdentity": { many: true, make: [["ses:CreateEmailIdentity", at("ses", `identity/${host}`)]] }, "AWS::Logs::MetricFilter": { many: true, make: [["logs:PutMetricFilter", at("logs", `log-group:/aws/lambda/${n}-api`)], ["logs:DescribeMetricFilters"]] },
      "AWS::CloudFront::CachePolicy": { many: true, make: [["cloudfront:CreateCachePolicy"], ["cloudfront:GetCachePolicy"]] },
      "AWS::IAM::Role": { make: [["iam:CreateRole", role(n), limit], ["iam:PutRolePolicy", role(n), limit], ["iam:TagRole", role(n)]], change: [["iam:UpdateAssumeRolePolicy", role(n), limit], ["iam:DeleteRole", role(n)]] },
      "AWS::IAM::RolePolicy": { make: [["iam:PutRolePolicy", role(n), limit]], change: [["iam:DeleteRolePolicy", role(n)]] },
      "AWS::Lambda::EventSourceMapping": { make: [["lambda:CreateEventSourceMapping", "*", feed]], change: [["lambda:UpdateEventSourceMapping", at("lambda", "event-source-mapping:x"), feed]] },
      "AWS::Lambda::Function": { make: [["lambda:CreateFunction", fn], ["iam:PassRole", role(n), { "iam:PassedToService": "lambda.amazonaws.com" }], ["s3:GetObject", `arn:aws:s3:::${n}-release-x/v1.2.3/harbor.zip`], ["ec2:DescribeSubnets"]] }, "AWS::Lambda::Permission": { make: [["lambda:AddPermission", fn]] },
      "AWS::Logs::LogGroup": { make: [["logs:CreateLogGroup", at("logs", `log-group:/aws/lambda/${n}-api`)], ["logs:CreateLogGroup", at("logs", `log-group:/aws/apigateway/${n}`)]], change: [["logs:PutRetentionPolicy", at("logs", `log-group:/aws/lambda/${n}-api:log-stream:`)]] },
      "AWS::RDS::DBCluster": { first: true, make: [["rds:CreateDBCluster", at("rds", `cluster:${n}`)], ["rds:CreateDBCluster", at("rds", "cluster-pg:default.aurora-postgresql16")], ["rds:CreateDBCluster", at("rds", `subgrp:${n}-databasesubnets-x`)], ["secretsmanager:CreateSecret", at("secretsmanager", "secret:rds!cluster-x")], ["kms:DescribeKey", at("kms", "key/x"), { "kms:ViaService": "rds.us-east-1.amazonaws.com" }]], change: [["rds:ModifyDBCluster", at("rds", `cluster:${n}`)]] },
      "AWS::RDS::DBInstance": { make: [["rds:CreateDBInstance", at("rds", `db:${n}-1`)]] }, "AWS::RDS::DBSubnetGroup": { make: [["rds:CreateDBSubnetGroup", at("rds", `subgrp:${n}-databasesubnets-x`)]] },
      "AWS::Route53::RecordSet": { make: [record, ["route53:GetChange", "arn:aws:route53:::change/C1"]] }, "AWS::S3::Bucket": { make: [["s3:CreateBucket", bucket], ["s3:PutBucketNotification", bucket], ["s3:PutLifecycleConfiguration", bucket], ["s3:PutEncryptionConfiguration", bucket], ...["CreateBucket", "PutBucketVersioning", "PutBucketObjectLockConfiguration"].map((a) => [`s3:${a}`, `arn:aws:s3:::${n}-kept-x`])] }, "AWS::S3::BucketPolicy": { make: [["s3:PutBucketPolicy", bucket]] },
      "AWS::SES::ConfigurationSet": { make: [["ses:CreateConfigurationSet", at("ses", `configuration-set/${n}`)]] }, "AWS::SES::ConfigurationSetEventDestination": { make: [["ses:CreateConfigurationSetEventDestination", at("ses", `configuration-set/${n}`)]] },
      "AWS::SNS::TopicPolicy": { make: [["sns:SetTopicAttributes", at("sns", `${n}-alerts`)]] },
      "AWS::SNS::Topic": { make: [["sns:CreateTopic", at("sns", `${n}-alerts`)], ["sns:Subscribe", at("sns", `${n}-alerts`)]] }, "AWS::SQS::Queue": { make: [["sqs:CreateQueue", queue], ["sqs:TagQueue", queue]] }, "AWS::SQS::QueuePolicy": { make: [["sqs:SetQueueAttributes", queue]] },
      "AWS::WAFv2::WebACL": { make: [["wafv2:CreateWebACL", at("wafv2", `global/webacl/${n}/x`)], ["wafv2:CreateWebACL", at("wafv2", "global/managedruleset/AWS/x")]], change: [["wafv2:UpdateWebACL", at("wafv2", `global/webacl/${n}/x`)]] },
      // The product's own limit and update role, which a stack with RolesBoundary does not make.
      "AWS::IAM::ManagedPolicy": { make: [] },
    };
  };
  const types = new Set(Object.values(product.Resources).map((x) => x.Type).filter((x) => x.startsWith("AWS::")));
  for (const s of services(filled())) {
    const first = services(filled({ Making: s.stage })).find((x) => x.stage === s.stage);
    for (const type of types) {
      const call = calls(s.name, s.id)[type];
      assert.ok(call, `${type} is new. Add what makes it here, and to infra/lib/deploys.mjs when the service role may not.`);
      if (call.elsewhere || (call.many && s.stage !== "hosted")) continue;
      for (const ask of call.make) assert.ok(first.can(...ask), `${s.name}, being made: ${ask[0]} ${ask[1] ?? ""}`);
      for (const ask of [...(call.change ?? []), ...(call.first ? [] : call.make)]) assert.ok(s.can(...ask), `${s.name}: ${ask[0]} ${ask[1] ?? ""}`);
    }
  }
});

test("whatever a function of the product is given, its limit allows, but for email", () => {
  for (const s of services(filled({ Making: "none" }))) {
    for (const [id, role] of kinds("AWS::IAM::Role")) {
      if (id === "DeployRole") continue;
      const kind = s.stage === "demo" ? ["IsDemo", "HoldsOne", "MakesDatabases"] : ["HoldsMany", "MakesDatabases", "SendsFromItsName", "HasHostname", "HasZone"];
      if (role.Condition && !kind.includes(role.Condition)) continue;
      const given = where(role.Properties.Policies, ...kind).flatMap((p) => p.PolicyDocument.Statement).filter((x) => x.Effect === "Allow");
      for (const g of given) for (const action of list(g.Action)) for (const resource of list(g.Resource)) {
        // Names as this stack fills them in. An id is replaced by one of the same kind.
        if (action === "ses:SendEmail") continue;
        const text = JSON.stringify(resource), word = resource["Fn::Sub"] ? [resource["Fn::Sub"]].flat()[0] : "";
        const on = text.includes("MasterUserSecret") ? usual[`${s.id}Secret`] : resource === "*" ? "*" : text.includes('"People"') ? at("cognito-idp", "userpool/x")
          : text.includes('"Bus"') ? at("events", `event-bus/${s.name}`) : resource["Fn::GetAtt"] ? at("sqs", `${s.name}-jobs`)
            : word.replace("${AWS::Partition}", "aws").replace("${AWS::Region}", "us-east-1").replaceAll("${AWS::AccountId}", ACCOUNT).replaceAll("${Stage}", s.stage).replace(/\$\{(Hostname|Domain)\}/, usual[`${s.id}Host`]).replace(/\$\{\w+\}/, "x");
        assert.ok(!on.includes("${") && on, `${id}: ${text}`);
        assert.ok(may(s.parts, action, on, { ...tag(s.name), ...request(s.name), "kms:ViaService": "ssm.us-east-1.amazonaws.com" }), `${s.name} ${id}: ${action} ${on}`);
      }
    }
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

test("everything fits what AWS takes, with long addresses", () => {
  const long = `${"a".repeat(52)}.example.com`, bare = (d) => JSON.stringify(d).length;
  for (const Making of ["none", ...STAGES]) for (const [id, x] of Object.entries(filled({ Making, DemoHost: long, HostedHost: long }))) {
    if (x.PolicyDocument) assert.ok(bare(x.PolicyDocument) <= 6144, `${id} has ${bare(x.PolicyDocument)}`);
    if (x.Policies) assert.ok(bare(x.Policies[0].PolicyDocument) <= 10240, `${id} has ${bare(x.Policies[0].PolicyDocument)}`);
    if (x.RoleName) assert.ok(x.RoleName.length <= 64);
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
