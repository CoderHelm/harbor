/**
 * What an install may do in the account.
 *
 * Boundary: the most any of its roles can ever do, whatever their own policies say.
 * DeployRole: what an update started from Harbor may do. The updater takes it for that one update.
 * Neither can reach anything whose name does not start with harbor-<stage>.
 *
 * CloudFormation keeps a role that was handed to it, for every later change of the stack and for its
 * deletion. So it is handed none: it works with the session of whoever starts the change. That is
 * the updater with DeployRole, or an administrator with their own rights.
 *
 * With RolesBoundary filled in, a pipeline outside the stack does the updates (infra/deploys). Then
 * the stack makes neither: its roles carry that boundary, and nothing in it can start an update.
 */
import { allow, arn, atEdge, iam, NAME, policy, ref, s3, sub, tags, when } from "./names.mjs";

/** Only on a server with many teams. Elsewhere it is not part of the policy at all. */
export const ifMany = (statement) => when("HoldsMany", statement);
/** Only the program that deletes a team for good. A role that something puts on keeps its own name here. */
export const isKeeper = { Condition: { ArnEquals: { "aws:PrincipalArn": sub(iam(`role/${NAME}-keeper`)) } } };
/** What makes and looks after a team's own pool of accounts. Each pool carries the install's tag. */
export const POOLS = ["cognito-idp:SetUserPoolMfaConfig", "cognito-idp:CreateUserPoolDomain", "cognito-idp:ListUserPoolClients", "cognito-idp:CreateUserPoolClient", "cognito-idp:CreateManagedLoginBranding", "cognito-idp:DeleteUserPoolDomain", "cognito-idp:DeleteUserPool"];
export const PEOPLE = ["cognito-idp:AdminCreateUser", "cognito-idp:AdminDisableUser", "cognito-idp:AdminEnableUser", "cognito-idp:AdminUserGlobalSignOut", "cognito-idp:AdminSetUserMFAPreference"];
const tagged = { StringEquals: { "aws:ResourceTag/harbor:install": sub(NAME) } };
/** Making a pool. AWS names no pool before it exists, so the tag it must carry is the limit. */
export const makesPools = () => [
  allow(["cognito-idp:CreateUserPool", "cognito-idp:TagResource"], "*", { Condition: { StringEquals: { "aws:RequestTag/harbor:install": sub(NAME) } } }),
  allow(["cognito-idp:ListUserPools", "cognito-idp:DescribeUserPoolDomain"], "*"),
  allow([...PEOPLE, ...POOLS], arn("cognito-idp", "userpool/*"), { Condition: tagged }),
];

const own = (service, kind) => arn(service, `${kind}${NAME}*`);
const WALL = [atEdge("wafv2", `global/webacl/${NAME}/*`), atEdge("wafv2", "global/managedruleset/*/*")];
const ZONE = "arn:${AWS::Partition}:route53:::hostedzone/${HostedZone}";

/** What the updater needs to make a change set and to start it. Everything in it is done by CloudFormation. */
const STARTS = ["cloudformation:CreateChangeSet", "cloudformation:ExecuteChangeSet"];

/** For the updater of a club's own install: its domain in SES, and the three records for it in the install's own zone. It can add and never
 * change or delete, and it cannot ask AWS for anything in the club's name. AWS narrows none of the questions. */
export const setsUpEmail = () => [
  allow(["ses:CreateEmailIdentity", "ses:TagResource"], arn("ses", "identity/*"), { Condition: { StringEquals: { "aws:RequestTag/harbor:install": sub(NAME) } } }),
  allow("ses:GetEmailIdentity", arn("ses", "identity/*")),
  allow("ses:GetAccount", "*"),
].map((s) => when("IsForAClub", s)).concat([
  allow("route53:GetHostedZone", ZONE),
  allow("route53:ChangeResourceRecordSets", ZONE, { Condition: {
    "ForAllValues:StringLike": { "route53:ChangeResourceRecordSetsNormalizedRecordNames": "*._domainkey.*" },
    "ForAllValues:StringEquals": { "route53:ChangeResourceRecordSetsRecordTypes": "CNAME", "route53:ChangeResourceRecordSetsActions": "CREATE" },
  } }),
].map((s) => when("IsForAClub", when("HasZone", s))));

/** For the helper, which makes the firewall where CloudFormation cannot. AWS lets nobody narrow the list. */
export const awayWall = () => [
  allow(["wafv2:CreateWebACL", "wafv2:UpdateWebACL", "wafv2:DeleteWebACL", "wafv2:TagResource"], WALL),
  allow("wafv2:ListWebACLs", "*"),
];

/** The update role, put together from its name. CloudFormation knows the name. For the address it would have to ask as this role, which may not read itself. */
export const updateRole = sub(iam("role/harbor-update/${Stage}/${DeployRole}"));

export function access() {
  const boundaryArn = ref("Boundary");
  const deployRole = iam("role/harbor-update/${Stage}/*");
  const wallLog = atEdge("logs", `log-group:aws-waf-logs-${NAME}*`);
  const boundary = policy(
    allow(["logs:CreateLogStream", "logs:PutLogEvents"], arn("logs", `log-group:/aws/lambda/${NAME}-*:*`)),
    allow(["ec2:CreateNetworkInterface", "ec2:DescribeNetworkInterfaces", "ec2:DeleteNetworkInterface", "ec2:AssignPrivateIpAddresses", "ec2:UnassignPrivateIpAddresses"], "*"),
    allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject", "s3:ListBucket", "s3:DeleteBucket"], ["release", "files"].flatMap((k) => [s3(k), s3(k, "/*")])),
    allow(["s3:GetObject", "s3:PutObject", "s3:PutObjectRetention", "s3:DeleteObject", "s3:DeleteObjectVersion", "s3:ListBucket", "s3:ListBucketVersions"], [s3("kept"), s3("kept", "/*")]),
    allow(["sqs:ReceiveMessage", "sqs:DeleteMessage", "sqs:GetQueueAttributes", "sqs:ChangeMessageVisibility"], arn("sqs", `${NAME}-*`)),
    // The account is the club's own, and it sends from any address it has proved there.
    allow("ses:SendEmail", [arn("ses", "identity/*"), arn("ses", `configuration-set/${NAME}`)]),
    allow("events:PutEvents", arn("events", `event-bus/${NAME}`)),
    allow("rds-db:connect", [arn("rds-db", "dbuser:*/harbor_app"), arn("rds-db", "dbuser:*/harbor_owner")]),
    allow(["rds-data:ExecuteStatement", "rds:DescribeDBClusters", when("IsForAClub", "rds:ModifyDBCluster")], arn("rds", `cluster:${NAME}`)),
    allow("sns:ListSubscriptionsByTopic", arn("sns", `${NAME}-alerts`)),
    // The database's own password, which RDS makes and keeps. Only the helper's role is also given it.
    allow("secretsmanager:GetSecretValue", arn("secretsmanager", "secret:rds!cluster-*")),
    allow("secretsmanager:GetSecretValue", arn("secretsmanager", `secret:${NAME}-payments-*`)),
    allow("lambda:InvokeFunction", arn("lambda", `function:${NAME}-migrate`)),
    allow("lambda:GetAccountSettings", "*"),
    allow(["logs:CreateLogGroup", "logs:PutRetentionPolicy", "logs:DeleteLogGroup"], arn("logs", `log-group:/aws/rds/cluster/${NAME}/postgresql*`)),
    allow(["lambda:GetFunctionConcurrency", "lambda:PutFunctionConcurrency", "lambda:DeleteFunctionConcurrency"], arn("lambda", `function:${NAME}-api`)),
    allow(["ssm:GetParameter", "ssm:GetParametersByPath", "ssm:PutParameter", "ssm:DeleteParameter", "ssm:DeleteParameters"], ["directory", "directory/*", "connections", "connections/*"].map((p) => arn("ssm", `parameter/${NAME}/${p}`))),
    allow(["kms:Encrypt", "kms:Decrypt"], arn("kms", "key/*"), { Condition: { StringEquals: { "kms:ViaService": sub("ssm.${AWS::Region}.amazonaws.com") } } }),
    // With many teams this is in makesPools, and AWS takes 6,144 characters for all of it.
    when("HoldsOne", allow(PEOPLE, arn("cognito-idp", "userpool/*"), { Condition: tagged })),
    allow(["cloudformation:DescribeStacks", "cloudformation:DescribeChangeSet", "cloudformation:DeleteChangeSet", "cloudformation:DescribeStackEvents"], ref("AWS::StackId")),
    allow("cloudformation:GetTemplateSummary", "*"),
    allow("sts:AssumeRole", deployRole),
    ifMany(allow("rds-db:connect", arn("rds-db", "dbuser:*/harbor_team_*"))),
    ifMany(allow("sts:AssumeRole", iam(`role/${NAME}-team-files`))),
    ifMany(allow("lambda:InvokeFunction", arn("lambda", `function:${NAME}-helper`))),
    ifMany(allow("s3:BypassGovernanceRetention", s3("kept", "/kept/*"), isKeeper)),
    ...makesPools().map(ifMany),
    ...awayWall().map((s) => when("AwayFromEdge", s)),
    ...setsUpEmail(),
  );

  const deploy = policy(
    allow(STARTS, ref("AWS::StackId")),
    // Everything else only while CloudFormation does it. AWS leaves the key out when nobody is in between, and then this holds as well.
    { Effect: "Deny", NotAction: STARTS, Resource: "*", Condition: { "ForAllValues:StringNotEquals": { "aws:CalledVia": "cloudformation.amazonaws.com" } } },
    allow("s3:GetObject", s3("release", "/*")),
    allow(["s3:CreateBucket", "s3:DeleteBucketPolicy", "s3:GetBucket*", "s3:GetEncryptionConfiguration", "s3:GetLifecycleConfiguration", "s3:ListBucket", "s3:PutBucket*", "s3:PutEncryptionConfiguration", "s3:PutLifecycleConfiguration"], [s3("release"), s3("files"), s3("kept")]),
    allow("lambda:*", [arn("lambda", `function:${NAME}-*`)]),
    allow(["lambda:CreateEventSourceMapping", "lambda:GetEventSourceMapping", "lambda:UpdateEventSourceMapping", "lambda:DeleteEventSourceMapping", "lambda:ListTags", "lambda:TagResource"], "*"),
    allow(["sqs:*"], arn("sqs", `${NAME}-*`)),
    allow(["sns:*"], arn("sns", `${NAME}-*`)),
    allow(["events:*"], [arn("events", `event-bus/${NAME}`), arn("events", `rule/${NAME}-*`)]),
    allow(["ses:CreateConfigurationSet", "ses:GetConfigurationSet*", "ses:DeleteConfigurationSet*", "ses:PutConfigurationSet*", "ses:CreateConfigurationSetEventDestination", "ses:UpdateConfigurationSetEventDestination", "ses:TagResource", "ses:UntagResource", "ses:ListTagsForResource"], arn("ses", `configuration-set/${NAME}`)),
    allow(["logs:CreateLogGroup", "logs:DeleteLogGroup", "logs:PutRetentionPolicy", "logs:DeleteRetentionPolicy", "logs:TagResource", "logs:UntagResource", "logs:ListTagsForResource"], [arn("logs", `log-group:/aws/lambda/${NAME}-*`), arn("logs", `log-group:/aws/apigateway/${NAME}*`), wallLog]),
    // AWS also asks for logs:DescribeIndexPolicies here and goes on without it, so a refusal of that one in CloudTrail harms nothing.
    allow(["logs:DescribeLogGroups", "logs:CreateLogDelivery", "logs:GetLogDelivery", "logs:UpdateLogDelivery", "logs:DeleteLogDelivery", "logs:ListLogDeliveries", "logs:PutResourcePolicy", "logs:DescribeResourcePolicies"], "*"),
    allow(["cloudwatch:PutMetricAlarm", "cloudwatch:DeleteAlarms", "cloudwatch:TagResource", "cloudwatch:UntagResource", "cloudwatch:ListTagsForResource"], arn("cloudwatch", `alarm:${NAME}-*`)),
    allow("cloudwatch:DescribeAlarms", "*"),
    allow(["cloudwatch:GetDashboard", "cloudwatch:PutDashboard", "cloudwatch:DeleteDashboards"], iam(`dashboard/${NAME}`).replace(":iam:", ":cloudwatch:")),
    allow(["rds:*"], ["cluster:", "cluster-pg:", "db:", "subgrp:", "cluster-snapshot:"].map((k) => own("rds", k))),
    allow("rds:Describe*", "*"),
    // It can make the secret for payment keys, and cannot read what is put in it.
    allow(["secretsmanager:CreateSecret", "secretsmanager:DescribeSecret", "secretsmanager:UpdateSecret", "secretsmanager:DeleteSecret", "secretsmanager:TagResource", "secretsmanager:UntagResource"], arn("secretsmanager", `secret:${NAME}-payments-*`)),
    allow(["apigateway:*"], ["arn:${AWS::Partition}:apigateway:${AWS::Region}::/apis", "arn:${AWS::Partition}:apigateway:${AWS::Region}::/apis/*", "arn:${AWS::Partition}:apigateway:${AWS::Region}::/tags/*"]),
    // These services give resources ids and not names, so the install's tag is what limits them.
    allow(["cognito-idp:*"], arn("cognito-idp", "userpool/*"), { Condition: tagged }),
    allow(["cognito-idp:DescribeUserPoolDomain"], "*"),
    allow(["cloudfront:*"], iam("distribution/*").replace(":iam:", ":cloudfront:"), { Condition: tagged }),
    allow(["cloudfront:*"], iam(`function/${NAME}-*`).replace(":iam:", ":cloudfront:")),
    // AWS lets nobody narrow this one. It makes a new function and touches no other.
    allow("cloudfront:CreateFunction", "*"),
    // The certificate and records for the host name, and no other name in that zone.
    allow(["acm:RequestCertificate", "acm:AddTagsToCertificate"], arn("acm", "*"), { Condition: { StringEquals: { "aws:RequestTag/harbor:install": sub(NAME) } } }),
    allow(["acm:DescribeCertificate", "acm:DeleteCertificate", "acm:ListTagsForCertificate", "acm:RemoveTagsFromCertificate"], arn("acm", "certificate/*"), { Condition: tagged }),
    allow("route53:ChangeResourceRecordSets", ZONE, { Condition: { "ForAllValues:StringLike": { "route53:ChangeResourceRecordSetsNormalizedRecordNames": [ref("Hostname"), sub("*.${Hostname}")] } } }),
    allow(["route53:GetHostedZone", "route53:ListResourceRecordSets"], ZONE),
    allow("route53:GetChange", "arn:${AWS::Partition}:route53:::change/*"),
    allow(["ec2:*"], "*", { Condition: tagged }),
    // A new thing has no tag yet, so making one is limited by the tag it is asked for with.
    allow(["ec2:CreateVpc", "ec2:CreateSubnet", "ec2:CreateRouteTable", "ec2:CreateInternetGateway", "ec2:CreateSecurityGroup", "ec2:CreateNatGateway", "ec2:CreateVpcEndpoint", "ec2:AllocateAddress"], "*", { Condition: { StringEquals: { "aws:RequestTag/harbor:install": sub(NAME) } } }),
    allow("ec2:CreateTags", "*", { Condition: { StringEquals: { "aws:RequestTag/harbor:install": sub(NAME) }, Null: { "ec2:CreateAction": "false" } } }),
    allow(["ec2:Describe*"], "*"),
    allow(["wafv2:*"], WALL),
    allow(["iam:GetRole", "iam:GetRolePolicy", "iam:ListRolePolicies", "iam:ListAttachedRolePolicies", "iam:TagRole", "iam:UntagRole", "iam:DeleteRole", "iam:DeleteRolePolicy"], iam(`role/${NAME}-*`)),
    // A role can be made or changed only while it carries the boundary.
    allow(["iam:CreateRole", "iam:PutRolePolicy", "iam:PutRolePermissionsBoundary", "iam:UpdateAssumeRolePolicy"], iam(`role/${NAME}-*`), { Condition: { StringEquals: { "iam:PermissionsBoundary": boundaryArn } } }),
    allow("iam:PassRole", iam(`role/${NAME}-*`), { Condition: { StringEquals: { "iam:PassedToService": "lambda.amazonaws.com" } } }),
    allow(["iam:GetPolicy", "iam:GetPolicyVersion", "iam:ListPolicyVersions"], boundaryArn),
    ifMany(allow(["ses:CreateEmailIdentity", "ses:DeleteEmailIdentity", "ses:GetEmailIdentity", "ses:PutEmailIdentity*", "ses:TagResource", "ses:UntagResource", "ses:ListTagsForResource"], arn("ses", "identity/${Hostname}"))),
    ifMany(allow(["cloudfront:CreateCachePolicy", "cloudfront:GetCachePolicy", "cloudfront:UpdateCachePolicy", "cloudfront:DeleteCachePolicy"], iam("cache-policy/*").replace(":iam:", ":cloudfront:"))),
    ifMany(allow(["logs:PutMetricFilter", "logs:DeleteMetricFilter"], arn("logs", `log-group:/aws/lambda/${NAME}-*`))),
    ifMany(allow("logs:DescribeMetricFilters", "*")),
    // No update deletes what holds data. The updater stops one that would before it begins, and this holds if it ever does not.
    { Effect: "Deny", Action: ["rds:DeleteDBCluster", "rds:DeleteDBClusterSnapshot", "rds:DeleteDBClusterAutomatedBackup", "cognito-idp:DeleteUserPool", "s3:DeleteBucket"], Resource: "*" },
    // It can change neither itself nor the boundary. Only an administrator of the account can.
    { Effect: "Deny", Action: ["iam:PutRolePolicy", "iam:DeleteRolePolicy", "iam:AttachRolePolicy", "iam:DetachRolePolicy", "iam:UpdateAssumeRolePolicy", "iam:PutRolePermissionsBoundary", "iam:DeleteRolePermissionsBoundary", "iam:DeleteRole", "iam:PassRole"], Resource: sub(deployRole) },
    { Effect: "Deny", Action: ["iam:DeleteRolePermissionsBoundary", "iam:CreatePolicyVersion", "iam:DeletePolicy", "iam:DeletePolicyVersion", "iam:SetDefaultPolicyVersion"], Resource: "*" },
  );

  return {
    Boundary: {
      Type: "AWS::IAM::ManagedPolicy", Condition: "UpdatesItself",
      Properties: { Path: sub("/harbor-update/${Stage}/"), Description: "The most any role of this Harbor install can do.", PolicyDocument: boundary },
    },
    DeployRole: {
      Type: "AWS::IAM::Role", Condition: "UpdatesItself",
      Properties: {
        Path: sub("/harbor-update/${Stage}/"), Description: "What an update started from Harbor may do.",
        // Named by its address in a condition, because the updater's own role is made after this one.
        AssumeRolePolicyDocument: policy({ Effect: "Allow", Principal: { AWS: sub(iam("root")) }, Action: "sts:AssumeRole", Condition: { ArnEquals: { "aws:PrincipalArn": sub(iam(`role/${NAME}-updater`)) } } }), Policies: [{ PolicyName: "deploy", PolicyDocument: deploy }], Tags: tags,
      },
    },
  };
}
