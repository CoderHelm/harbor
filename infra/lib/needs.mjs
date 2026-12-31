/**
 * What a stack of Harbor asks of the roles it is deployed with. The tests hold infra/lib/deploys.mjs against
 * this list, and a deploy from GitHub holds the roles that are in AWS against it before it changes anything.
 */
import { partOf } from "../../installer/lib/commands.mjs";
import { may } from "./may.mjs";
import { where } from "./where.mjs";

const list = (v) => [v].flat();
const tag = (name) => ({ "aws:ResourceTag/harbor:install": name });
const request = (name) => ({ "aws:RequestTag/harbor:install": name });

/** For each kind of thing: to make it, and to change it. One that is made only with a new stack says so. */
export function calls({ name: n, account, host, zone, gateway, boundary }) {
  const at = (service, rest) => `arn:aws:${service}:us-east-1:${account}:${rest}`;
  const cf = (rest) => `arn:aws:cloudfront::${account}:${rest}`, role = (of) => `arn:aws:iam::${account}:role/${of}-api`, gate = (rest) => `arn:aws:apigateway:us-east-1::/${rest}`;
  const limit = { "iam:PermissionsBoundary": boundary };
  const group = [at("ec2", "security-group/sg-1"), tag(n)], record = ["route53:ChangeResourceRecordSets", `arn:aws:route53:::hostedzone/${zone}`, { "route53:ChangeResourceRecordSetsNormalizedRecordNames": [host, `_x.${host}`] }];
  const queue = at("sqs", `${n}-jobs`), fn = at("lambda", `function:${n}-api`), feed = { "lambda:FunctionArn": fn }, bucket = `arn:aws:s3:::${n}-files-x`, pool = [at("cognito-idp", "userpool/x"), tag(n)], ec2 = (kind) => at("ec2", `${kind}/x-1`);
  const made = (kind, call) => ({ make: [[`ec2:Create${call}`, ec2(kind), request(n)], ["ec2:CreateTags", ec2(kind), { ...request(n), "ec2:CreateAction": `Create${call}` }]], change: [["ec2:CreateTags", ec2(kind), tag(n)]] });
  return {
    "AWS::ApiGatewayV2::Api": { first: true, make: [["apigateway:POST", gate("apis")]], change: [["apigateway:PATCH", gate(`apis/${gateway}`)]] },
    "AWS::ApiGatewayV2::Integration": { make: [["apigateway:POST", gate(`apis/${gateway}/integrations`)]], change: [["apigateway:PATCH", gate(`apis/${gateway}/integrations/i`)]] },
    "AWS::ApiGatewayV2::Route": { make: [["apigateway:POST", gate(`apis/${gateway}/routes`)]] }, "AWS::ApiGatewayV2::Stage": { make: [["apigateway:POST", gate(`apis/${gateway}/stages`)], ["logs:CreateLogDelivery"]], change: [["apigateway:PATCH", gate(`apis/${gateway}/stages/$default`)]] },
    "AWS::CertificateManager::Certificate": { first: true, make: [["acm:RequestCertificate", "*", request(n)], record], change: [["acm:DescribeCertificate", at("acm", "certificate/x"), tag(n)]] },
    "AWS::CloudFront::Distribution": { first: true, make: [["cloudfront:CreateDistribution", "*", request(n)], ["cloudfront:TagResource", cf("distribution/E1"), request(n)]], change: [["cloudfront:UpdateDistribution", cf("distribution/E1"), tag(n)]] },
    "AWS::CloudFront::Function": { make: [["cloudfront:CreateFunction"], ["cloudfront:PublishFunction", cf(`function/${n}-address`)]], change: [["cloudfront:UpdateFunction", cf(`function/${n}-address`)]] }, "AWS::CloudWatch::Alarm": { make: [["cloudwatch:PutMetricAlarm", at("cloudwatch", `alarm:${n}-failing`)]] }, "AWS::CloudWatch::Dashboard": { make: [["cloudwatch:PutDashboard", `arn:aws:cloudwatch::${account}:dashboard/${n}`]] },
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
    "AWS::Logs::LogGroup": { make: [["logs:CreateLogGroup", at("logs", `log-group:/aws/lambda/${n}-api`)], ["logs:CreateLogGroup", at("logs", `log-group:/aws/apigateway/${n}`)], ["logs:CreateLogGroup", at("logs", `log-group:aws-waf-logs-${n}`)]], change: [["logs:PutRetentionPolicy", at("logs", `log-group:/aws/lambda/${n}-api:log-stream:`)]] },
    "AWS::RDS::DBCluster": { first: true, make: [["rds:CreateDBCluster", at("rds", `cluster:${n}`)], ["rds:CreateDBCluster", at("rds", "cluster-pg:default.aurora-postgresql16")], ["rds:CreateDBCluster", at("rds", `subgrp:${n}-databasesubnets-x`)], ["secretsmanager:CreateSecret", at("secretsmanager", "secret:rds!cluster-x")], ["kms:DescribeKey", at("kms", "key/x"), { "kms:ViaService": "rds.us-east-1.amazonaws.com" }]], change: [["rds:ModifyDBCluster", at("rds", `cluster:${n}`)], ["rds:ModifyDBCluster", at("rds", `cluster-pg:${n}-postgresql16`)]] },
    "AWS::RDS::DBClusterParameterGroup": { make: ["CreateDBClusterParameterGroup", "ModifyDBClusterParameterGroup", "AddTagsToResource"].map((a) => [`rds:${a}`, at("rds", `cluster-pg:${n}-postgresql16`)]) },
    "AWS::RDS::DBInstance": { make: [["rds:CreateDBInstance", at("rds", `db:${n}-1`)]] }, "AWS::RDS::DBSubnetGroup": { make: [["rds:CreateDBSubnetGroup", at("rds", `subgrp:${n}-databasesubnets-x`)]] },
    "AWS::Route53::RecordSet": { make: [record, ["route53:GetChange", "arn:aws:route53:::change/C1"]] }, "AWS::S3::Bucket": { make: [["s3:CreateBucket", bucket], ["s3:PutBucketNotification", bucket], ["s3:PutLifecycleConfiguration", bucket], ["s3:PutEncryptionConfiguration", bucket], ...["CreateBucket", "PutBucketVersioning", "PutBucketObjectLockConfiguration"].map((a) => [`s3:${a}`, `arn:aws:s3:::${n}-kept-x`])] }, "AWS::S3::BucketPolicy": { make: [["s3:PutBucketPolicy", bucket]] },
    "AWS::SES::ConfigurationSet": { make: [["ses:CreateConfigurationSet", at("ses", `configuration-set/${n}`)]] }, "AWS::SES::ConfigurationSetEventDestination": { make: [["ses:CreateConfigurationSetEventDestination", at("ses", `configuration-set/${n}`)]] },
    "AWS::SNS::TopicPolicy": { make: [["sns:SetTopicAttributes", at("sns", `${n}-alerts`)]] },
    "AWS::SNS::Topic": { make: [["sns:CreateTopic", at("sns", `${n}-alerts`)], ["sns:Subscribe", at("sns", `${n}-alerts`)]] }, "AWS::SQS::Queue": { make: [["sqs:CreateQueue", queue], ["sqs:TagQueue", queue]] }, "AWS::SQS::QueuePolicy": { make: [["sqs:SetQueueAttributes", queue]] },
    "AWS::WAFv2::WebACL": { make: [["wafv2:CreateWebACL", at("wafv2", `global/webacl/${n}/x`)], ["wafv2:CreateWebACL", at("wafv2", "global/managedruleset/AWS/x")]], change: [["wafv2:UpdateWebACL", at("wafv2", `global/webacl/${n}/x`)]] },
    "AWS::WAFv2::LoggingConfiguration": { make: [["wafv2:PutLoggingConfiguration", at("wafv2", `global/webacl/${n}/x`)], ...["logs:CreateLogDelivery", "logs:PutResourcePolicy", "logs:DescribeResourcePolicies"].map((a) => [a, "*", { "aws:ViaAWSService": "true" }])] },
    // The product's own limit and update role, which a stack with RolesBoundary does not make.
    "AWS::IAM::ManagedPolicy": { make: [] },
  };
}

/** Each call CloudFormation makes for this template. `making` is for a stack that is not there yet. `unknown` hears of a kind that is not in the list. */
export function toDeploy(template, stack, { making, many, unknown }) {
  const known = calls(stack);
  return [...new Set(Object.values(template.Resources ?? {}).map((x) => x.Type))].filter((type) => type.startsWith("AWS::")).flatMap((type) => {
    const call = known[type];
    if (!call) { unknown(type); return []; }
    if (call.elsewhere || (call.many && !many)) return [];
    return [...(making ? [] : call.change ?? []), ...(making || !call.first ? call.make : [])].map((ask) => ({ type, ask }));
  });
}

/** Each call the functions of this template make at run time, but for the emails of the demo, which may send none. Every role in the stack carries a limit, and without a right in it the call fails. `secret` is the database's password. */
export function toRun(template, { name, account, host, secret }, stage) {
  const at = (service, rest) => `arn:aws:${service}:us-east-1:${account}:${rest}`;
  const kind = stage === "demo" ? ["IsDemo", "HoldsOne", "MakesDatabases"] : ["HoldsMany", "MakesDatabases", "SendsFromItsName", "HasHostname", "HasZone", "RunsByTheClock"];
  const here = Object.entries(template.Resources ?? {}).filter(([, x]) => !x.Condition || kind.includes(x.Condition));
  const roles = here.filter(([id, x]) => x.Type === "AWS::IAM::Role" && id !== "DeployRole");
  const apart = (id) => here.filter(([, x]) => x.Type === "AWS::IAM::RolePolicy" && x.Properties.RoleName.Ref === id).map(([, x]) => x.Properties);
  return roles.flatMap(([id, role]) => where([...role.Properties.Policies ?? [], ...apart(id)], ...kind).flatMap((p) => p.PolicyDocument.Statement).filter((s) => s.Effect === "Allow").flatMap((s) => list(s.Action).filter((action) => stage !== "demo" || action !== "ses:SendEmail").flatMap((action) => list(s.Resource).map((resource) => {
    // Names as this stack fills them in. An id is replaced by one of the same kind.
    const text = JSON.stringify(resource), word = resource["Fn::Sub"] ? list(resource["Fn::Sub"])[0] : "";
    const on = text.includes("MasterUserSecret") ? secret : resource === "*" ? "*" : text.includes('"People"') ? at("cognito-idp", "userpool/x")
      : text.includes('"Bus"') ? at("events", `event-bus/${name}`) : resource["Fn::GetAtt"] ? at("sqs", `${name}-jobs`)
        : word.replace("${AWS::Partition}", "aws").replace("${AWS::Region}", "us-east-1").replaceAll("${AWS::AccountId}", account).replaceAll("${Stage}", stage).replace(/\$\{(Hostname|Domain)\}/, host).replace(/\$\{\w+\}/, "x");
    const as = role.Properties.RoleName?.["Fn::Sub"]?.replaceAll("${Stage}", stage);
    return { type: id, ask: [action, on, { "aws:PrincipalArn": as && `arn:aws:iam::${account}:role/${as}`, ...tag(name), ...request(name), "kms:ViaService": "ssm.us-east-1.amazonaws.com" }] };
  }))));
}

const PATH = /^(arn:aws[a-z-]*:iam::(\d{12}):)role(\/harbor-deploys\/harbor-deploys-(demo|hosted)-service)$/;
const AGAIN = "An administrator applies infra/deploys/template.yaml again, see infra/deploys/README.md. Nothing was changed.";

/** Holds the roles in AWS against what this template needs, and stops with every right that is missing. `there` is the stack, when there is one. */
export async function mayDeploy(io, { role, boundary, template, host, zone, there, region }) {
  const [, start, account, rest, stage] = PATH.exec(role) ?? [];
  if (!stage) throw new Error("--role is not a service role of infra/deploys. Nothing was changed.");
  const read = async (policy) => {
    const { Policy } = await io.aws(["iam", "get-policy", "--policy-arn", policy]);
    return (await io.aws(["iam", "get-policy-version", "--policy-arn", policy, "--version-id", Policy.DefaultVersionId])).PolicyVersion.Document;
  };
  const [service, parts] = await Promise.all([read(`${start}policy${rest}-limit`), read(boundary)]).catch((e) => {
    if (/AccessDenied|NoSuchEntity|not authorized/.test(e.message)) throw new Error(`The roles in AWS are older than this deploy. ${AGAIN}`);
    throw e;
  });
  const name = `harbor-${stage}`, wanted = JSON.parse(template);
  const stack = {
    name, account, host, boundary, gateway: (there && (await partOf(io, name, "Gateway", region))?.PhysicalResourceId) ?? "new",
    zone: zone || there?.Parameters.find((p) => p.ParameterKey === "HostedZone")?.ParameterValue,
    // Its name is made up by RDS and only the limit has it. That the function may read one at all is what can be seen here.
    secret: parts.Statement.filter((s) => s.Effect === "Allow" && list(s.Action).includes("secretsmanager:GetSecretValue")).flatMap((s) => list(s.Resource))[0] ?? "none",
  };
  const unknown = (type) => io.say(`${type} is not in infra/lib/needs.mjs, so nobody knows yet whether the role may make it.`);
  const lacks = (document, asks) => asks.filter(({ ask: [action, on, has] }) => !may(document, action, on, { "aws:ResourceAccount": account, ...has })).map(({ type, ask }) => `  ${ask[0]}, for ${type}`);
  const missing = [...lacks(service, toDeploy(wanted, stack, { making: !there, many: stage === "hosted", unknown })), ...lacks(parts, toRun(wanted, stack, stage))];
  if (missing.length) throw new Error(`The roles in AWS lack what this version needs:\n${[...new Set(missing)].join("\n")}\n${AGAIN}`);
}
