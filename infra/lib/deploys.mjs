/**
 * The roles GitHub deploys Harbor with. An administrator applies them once.
 *
 *   infra/deploys/template.yaml is written from here:  node infra/deploys/build.mjs
 *
 * For each environment on GitHub there is one role, and only a job in that environment can take it.
 *
 *   website   may write the site's bucket and change the site's stack and distribution.
 *   demo      may start CloudFormation on harbor-demo, and hand it one service role.
 *   hosted    the same for harbor-hosted.
 *   releases  may add a release's template to its bucket, and nothing else.
 *
 * The service role makes what is in the stack. Two policies hold it:
 *   its limit         what a Harbor stack is made of, by name, by tag or by the exact id
 *   the parts' limit  carried by every role it makes. Without it, it can make none
 *
 * Some things have no name to go by before they exist. Making says which stack is being made for
 * the first time, and only that one's service role has the wider rights for it.
 */
import { access } from "./access.mjs";
import { allow, arn, iam, policy, ref, sub, when } from "./names.mjs";
import { publisher } from "./releases.mjs";
import { where } from "./where.mjs";

export const STAGES = ["demo", "hosted"];
const PATH = "/harbor-deploys/";
const GITHUB = "token.actions.githubusercontent.com";
const ACCOUNT = { StringEquals: { "aws:ResourceAccount": ref("AWS::AccountId") } };
const cloudfront = (rest) => iam(rest).replace(":iam:", ":cloudfront:");
const bucket = (rest) => `arn:\${AWS::Partition}:s3:::${rest}`;
const gateway = (rest) => `arn:\${AWS::Partition}:apigateway:\${AWS::Region}::/${rest}`;
const capital = (word) => word[0].toUpperCase() + word.slice(1);
const forStage = (stage) => ({ name: `harbor-${stage}`, id: capital(stage), making: `Making${capital(stage)}` });

/** Only a job in this one environment of this one repository. No wildcard, so StringEquals. */
const trust = (environment) => policy({
  Effect: "Allow", Action: "sts:AssumeRoleWithWebIdentity",
  Principal: { Federated: when("MakesProvider", ref("Provider"), sub(iam(`oidc-provider/${GITHUB}`))) },
  Condition: { StringEquals: { [`${GITHUB}:aud`]: "sts.amazonaws.com", [`${GITHUB}:sub`]: sub(`repo:\${Owner}/\${Repository}:environment:${environment}`) } },
});
const role = (Condition, name, Description, rest) => ({
  Type: "AWS::IAM::Role", Condition,
  Properties: { Path: PATH, RoleName: `harbor-deploys-${name}`, Description, ...rest, Tags: [{ Key: "Name", Value: `harbor-deploys-${name}` }] },
});
const limit = (Condition, name, Description, PolicyDocument) => ({
  Type: "AWS::IAM::ManagedPolicy", Condition, Properties: { Path: PATH, ManagedPolicyName: `harbor-deploys-${name}`, Description, PolicyDocument },
});

/** What a stack is made of, by the kind of name AWS gives it. */
function parts({ name, id, making }) {
  const tagged = { StringEquals: { "aws:ResourceTag/harbor:install": name } };
  const newlyTagged = { StringEquals: { "aws:RequestTag/harbor:install": name } };
  const network = ["subnet", "security-group", "route-table", "vpc-endpoint"].map((kind) => arn("ec2", `${kind}/*`));
  const creating = ["CreateVpc", "CreateSubnet", "CreateSecurityGroup", "CreateRouteTable", "CreateVpcEndpoint"];
  const via = (...services) => ({ StringEquals: { "kms:ViaService": services.map((s) => sub(`${s}.\${AWS::Region}.amazonaws.com`)) } });
  return {
    // These carry the stack's name, so the name is the limit.
    named: [
      arn("lambda", `function:${name}-*`), arn("sqs", `${name}-*`), arn("sns", `${name}-*`), arn("events", `event-bus/${name}`), arn("events", `rule/${name}-*`),
      arn("logs", `log-group:*${name}*`), arn("cloudwatch", `alarm:${name}-*`), iam(`dashboard/${name}`).replace(":iam:", ":cloudwatch:"),
      arn("rds", `*:${name}`), arn("rds", `*:${name}-*`),
      arn("wafv2", `global/webacl/${name}/*`), cloudfront(`function/${name}-*`),
      ...(id === "Hosted" ? [arn("ses", "identity/${HostedHost}")] : []),
      // AWS's own things that a database and a firewall start from.
      arn("rds", "*pg:default.*"), arn("rds", "og:default:*"), arn("wafv2", "global/managedruleset/*/*"),
    ],
    buckets: [bucket(`${name}-release-*`), bucket(`${name}-files-*`), bucket(`${name}-kept-*`)],
    roles: iam(`role/${name}-*`),
    tagged, newlyTagged,
    always: [
      // New parts of the network carry the tag from their first moment, and only then. A thing that is there cannot be given it.
      allow("ec2:CreateVpc", arn("ec2", "vpc/*"), { Condition: newlyTagged }),
      allow(creating.slice(1).map((a) => `ec2:${a}`), network, { Condition: newlyTagged }),
      allow("ec2:CreateTags", arn("ec2", "*/*"), { Condition: { StringEquals: { ...newlyTagged.StringEquals, "ec2:CreateAction": creating } } }),
      // The rule itself has no tag. The group it goes into is asked about too, and that one needs it.
      allow("ec2:AuthorizeSecurityGroup*gress", arn("ec2", "security-group-rule/*")),
      allow("lambda:*EventSourceMapping", "*", { Condition: { ArnLike: { "lambda:FunctionArn": sub(arn("lambda", `function:${name}-*`)) } } }),
      // API Gateway gives an id, and AWS does not say that what is inside takes over its tag. So this one by its id.
      when(making, allow("apigateway:*", ["apis", "apis/*", "tags/*"].map(gateway)), when(`${id}HasGateway`, allow("apigateway:*", ["", "/*"].map((rest) => gateway(`apis/\${${id}Gateway}${rest}`))))),
      // The records of this one address and what is below it, and no other name in the zone.
      allow("route53:ChangeResourceRecordSets", "arn:${AWS::Partition}:route53:::hostedzone/${Zone}", { Condition: {
        "ForAllValues:StringLike": { "route53:ChangeResourceRecordSetsNormalizedRecordNames": [ref(`${id}Host`), sub(`*.\${${id}Host}`)] },
        Null: { "route53:ChangeResourceRecordSetsNormalizedRecordNames": "false" },
      } }),
      allow(["route53:GetHostedZone", "route53:ListResourceRecordSets", "route53:GetChange"], ["hostedzone/${Zone}", "change/*"].map((x) => `arn:\${AWS::Partition}:route53:::${x}`)),
      // Looking, and three things AWS lets nobody narrow. Making a CloudFront function touches no other.
      allow(["ec2:Describe*", "rds:Describe*", "logs:Describe*", "cloudwatch:DescribeAlarms", "cognito-idp:DescribeUserPoolDomain", "cloudfront:CreateFunction",
        ...(id === "Hosted" ? ["cloudfront:CreateCachePolicy", "cloudfront:GetCachePolicy*"] : []),
        // The delivery of the gateway's log. While the stack is made that is all five calls there are, and later never the one that deletes.
        ...["logs:CreateLogDelivery", "logs:GetLogDelivery", "logs:ListLogDeliveries", "logs:UpdateLogDelivery"].map((a) => when(making, ref("AWS::NoValue"), a)),
        ...["logs:*LogDeliver*", "logs:PutResourcePolicy", ...(id === "Hosted" ? ["cloudfront:DeleteCachePolicy"] : [])].map((a) => when(making, a))], "*"),
      // For the firewall while its log is set up. The condition refuses a direct call, but does not say which service calls.
      when(making, ref("AWS::NoValue"), allow(["logs:DeleteLogDelivery", "logs:PutResourcePolicy"], "*", { Condition: { Bool: { "aws:ViaAWSService": "true" } } })),
    ],
    // Only for the stack that Making names. Most of these cannot tell a thing being made from one that is there.
    making: [
      allow(["cognito-idp:CreateUserPool", "cognito-idp:TagResource", "acm:RequestCertificate", "acm:AddTagsToCertificate", "cloudfront:CreateDistribution", "cloudfront:TagResource"], "*", { Condition: newlyTagged }),
      allow(["secretsmanager:CreateSecret", "secretsmanager:TagResource"], arn("secretsmanager", "secret:rds!cluster-*")),
      allow(["kms:DescribeKey", "kms:CreateGrant", "kms:Decrypt", "kms:GenerateDataKey"], arn("kms", "key/*"), { Condition: via("rds", "secretsmanager") }),
      allow("iam:CreateServiceLinkedRole", iam("role/aws-service-role/*"), { Condition: { StringEquals: { "iam:AWSServiceName": ["rds.amazonaws.com", "ops.apigateway.amazonaws.com"] } } }),
    ],
  };
}

/**
 * What the service role may do, and its limit as well: one policy that is both. So no other policy
 * put on the role gives it more, and there is one list to read. What is not in it, it cannot do.
 */
function service(stage) {
  const at = forStage(stage), p = parts(at);
  return policy(
    allow(["lambda", "sqs", "sns", "events", "logs", "cloudwatch", "rds", "wafv2", "cloudfront", ...(at.id === "Hosted" ? ["ses"] : [])].map((s) => `${s}:*`), p.named),
    // How this stack's email is sent and where it is told what came back. Not the sending.
    allow(["ses:*Configuration*", "ses:*ag*"], arn("ses", `configuration-set/${at.name}`)),
    // The buckets themselves, and of what is in them only the program and the template.
    allow(["s3:CreateBucket", "s3:DeleteBucket*", "s3:GetBucket*", "s3:Get*Configuration", "s3:List*", "s3:PutBucket*", "s3:Put*Configuration", "s3:*agResource"], p.buckets),
    allow("s3:GetObject", [bucket(`${at.name}-release-*/*`), bucket("harbor-install-${AWS::AccountId}-*/*")]),
    // These services give ids and not names, so the stack's own tag is what limits them.
    allow(["ec2:*", "cognito-idp:*", "cloudfront:*", "acm:*"], "*", { Condition: p.tagged }),
    ...p.always,
    // A role inside the stack is made or changed only while it carries the parts' limit.
    allow(["iam:GetRole*", "iam:List*", "iam:*agRole", "iam:DeleteRole", "iam:DeleteRolePolicy", "iam:UpdateRoleDescription"], p.roles),
    allow(["iam:CreateRole", "iam:PutRolePolicy", "iam:PutRolePermissionsBoundary", "iam:UpdateAssumeRolePolicy"], p.roles, { Condition: { StringEquals: { "iam:PermissionsBoundary": ref(`${at.id}Parts`) } } }),
    allow("iam:PassRole", p.roles, { Condition: { StringEquals: { "iam:PassedToService": "lambda.amazonaws.com" } } }),
    ...p.making.map((s) => when(at.making, s)),
  );
}

/** What a role inside the stack can do at most. The product's own limit, without the parts for updating itself, for one stack by its name. */
function partsLimit(stage) {
  // A club sends from any address it proved to be its own. These stacks share an account, so hosted sends from its one address and the demo from none.
  const { name, id, making } = forStage(stage);
  // Some of it is only for a server with many teams.
  const all = where(access().Boundary.Properties.PolicyDocument.Statement, stage === "hosted" ? "HoldsMany" : "HoldsOne");
  const own = all.filter((s) => ![s.Action].flat().some((a) => /^(cloudformation|iam|secretsmanager|ses):/.test(a)) && !JSON.stringify(s.Resource).includes("role/harbor-update/"));
  const here = JSON.parse(JSON.stringify(own), (_, value) => {
    const text = value?.["Fn::Sub"];
    if (!text) return value;
    const whole = [text].flat()[0].replaceAll("${Stage}", stage).replace(/(\$\{AWS::AccountId\}-)?\$\{(Install|Own)\}/, "*");
    return whole.includes("${") ? sub(whole) : whole;
  });
  // The database's first password. RDS makes its name up, so once it is there it is given here.
  const secret = when(`${id}HasSecret`, allow("secretsmanager:GetSecretValue", ref(`${id}Secret`)), when(making, allow("secretsmanager:GetSecretValue", arn("secretsmanager", "secret:rds!cluster-*"))));
  const teams = stage === "hosted" ? [
    // Giving a pool the tag would make it Harbor's, so never one that another stack made.
    { Effect: "Deny", Action: "cognito-idp:TagResource", Resource: "*", Condition: { Null: { "aws:ResourceTag/aws:cloudformation:stack-name": "false" }, StringNotEquals: { "aws:ResourceTag/aws:cloudformation:stack-name": name } } },
    allow("ses:SendEmail", [arn("ses", "identity/${HostedHost}"), arn("ses", `configuration-set/${name}`)]),
  ] : [];
  return policy(...here, secret, ...teams);
}

/** Starts CloudFormation on one stack, always with the service role, and never deletes it. */
function starter(stage) {
  const { name, id, making } = forStage(stage);
  const stack = arn("cloudformation", `stack/${name}/*`);
  const service = sub(iam(`role${PATH}harbor-deploys-${stage}-service`));
  const withService = { Condition: { StringEquals: { "cloudformation:RoleArn": service } } };
  return policy(
    allow(["cloudformation:DescribeStacks", "cloudformation:DescribeStackEvents", "cloudformation:DescribeStackResources", "cloudformation:DescribeEvents", "cloudformation:DescribeChangeSet", "cloudformation:DeleteChangeSet", "cloudformation:ExecuteChangeSet", "cloudformation:GetTemplate"], stack),
    allow(["cloudformation:CreateChangeSet", "cloudformation:UpdateStack"], stack, withService),
    when(making, allow("cloudformation:CreateStack", stack, withService)),
    allow("cloudformation:GetTemplateSummary", "*"),
    // To see before a deploy whether the service role and the parts may do what the new version needs.
    allow(["iam:GetPolicy", "iam:GetPolicyVersion"], ["service", "parts"].map((of) => iam(`policy${PATH}harbor-deploys-${stage}-${of}-limit`))),
    { Effect: "Allow", Action: "iam:PassRole", Resource: service, Condition: { StringEquals: { "iam:PassedToService": "cloudformation.amazonaws.com" } } },
    // A template this size goes through a bucket that lives for the minutes it is needed, and a program that is no release into the stack's own.
    allow(["s3:CreateBucket", "s3:DeleteBucket", "s3:PutObject", "s3:GetObject", "s3:DeleteObject"], [bucket("harbor-install-${AWS::AccountId}-*"), bucket("harbor-install-${AWS::AccountId}-*/*")], { Condition: ACCOUNT }),
    ...(id === "Demo" ? [allow("s3:PutObject", bucket(`${name}-release-*/v*/harbor.zip`), { Condition: ACCOUNT })] : []),
  );
}

const website = policy(
  allow(["cloudformation:DescribeStacks", "cloudformation:DescribeStackEvents", "cloudformation:DescribeEvents", "cloudformation:CreateChangeSet", "cloudformation:DescribeChangeSet", "cloudformation:ExecuteChangeSet", "cloudformation:DeleteChangeSet", "cloudformation:GetTemplateSummary"], arn("cloudformation", "stack/harbor-site/*")),
  allow("cloudformation:GetTemplateSummary", "*"),
  allow(["s3:ListBucket", "s3:GetBucket*", "s3:PutBucket*", "s3:GetEncryptionConfiguration", "s3:PutEncryptionConfiguration", "s3:GetLifecycleConfiguration", "s3:PutLifecycleConfiguration"], bucket("harbor-site-${AWS::AccountId}")),
  allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], bucket("harbor-site-${AWS::AccountId}/*")),
  allow(["cloudfront:CreateInvalidation", "cloudfront:GetInvalidation", "cloudfront:GetDistribution", "cloudfront:GetDistributionConfig", "cloudfront:UpdateDistribution", "cloudfront:ListTagsForResource"], cloudfront("distribution/${SiteDistribution}")),
  allow(["cloudfront:DescribeFunction", "cloudfront:GetFunction", "cloudfront:UpdateFunction", "cloudfront:PublishFunction", "cloudfront:ListTagsForResource"], cloudfront("function/harbor-site-*")),
  // The one policy with the website's headers. Others in the account belong to other products.
  allow("cloudfront:UpdateResponseHeadersPolicy", cloudfront("response-headers-policy/${SiteHeaders}")),
  // To change the distribution, CloudFormation first reads what it refers to.
  allow(["cloudfront:GetOriginAccessControl", "cloudfront:GetResponseHeadersPolicy"], "*"),
);

export function deploys() {
  const HOST = "^$|^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\\.)+[a-z]{2,63}$";
  const perStage = (make) => Object.assign({}, ...STAGES.map((stage) => make(forStage(stage), stage)));
  const text = (Description, AllowedPattern, Default = "") => ({ Type: "String", Default, AllowedPattern, Description });
  const filled = (name) => ({ "Fn::Not": [{ "Fn::Equals": [{ Ref: name }, ""] }] });
  return {
    AWSTemplateFormatVersion: "2010-09-09",
    Description: "The roles GitHub deploys Harbor with, one for each environment. An administrator applies this. Written by infra/deploys/build.mjs.",
    Parameters: {
      // With the numbers GitHub puts behind each name, a name somebody else takes later is not let in.
      Owner: text("Who owns the repository, as GitHub writes it in the subject: the name, @ and the number.", "^[A-Za-z0-9-]+(@[0-9]+)?$", "CoderHelm@272026698"),
      Repository: text("The repository, in the same way.", "^[A-Za-z0-9._-]+(@[0-9]+)?$", "harbor@1506397005"),
      MakeProvider: { Type: "String", Default: "no", AllowedValues: ["no", "yes"], Description: "An account holds one identity provider for GitHub, and most have it. yes makes it." },
      Making: { Type: "String", Default: "none", AllowedValues: ["none", ...STAGES], Description: "The stack GitHub is about to make for the first time. Set it back to none when the stack is there." },
      Zone: text("The id of the Route 53 zone of the addresses below.", "^$|^Z[A-Z0-9]{1,31}$"),
      SiteDistribution: text("The id of the website's CloudFront distribution. Empty: no role for the website.", "^$|^E[A-Z0-9]{5,31}$"),
      Releases: { Type: "String", Default: "no", AllowedValues: ["no", "yes"], Description: "yes makes the role that puts the template of a release into its bucket (infra/releases)." },
      SiteHeaders: text("The id of the website's policy for headers in CloudFront. Needed with SiteDistribution.", "^$|^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$"),
      ...perStage(({ id, name }, stage) => ({
        // AWS makes a certificate for a name of up to 64 characters. The policies have room for that.
        [`${id}Host`]: { ...text(`The address of ${name}. Empty: no roles for ${stage}.`, HOST), MaxLength: 64 },
        [`${id}Gateway`]: text(`The id of the API Gateway of ${name}. Empty only until the stack is there.`, "^$|^[a-z0-9]{6,20}$"),
        [`${id}Secret`]: text(`The ARN of the secret RDS keeps the password of ${name} in. Empty only until the stack is there.`, "^$|^arn:aws[a-z-]*:secretsmanager:[a-z0-9-]+:[0-9]{12}:secret:rds!cluster-[A-Za-z0-9-]+$"),
      })),
    },
    Rules: {
      Region: { Assertions: [{ Assert: { "Fn::Equals": [ref("AWS::Region"), "us-east-1"] }, AssertDescription: "Harbor's own address needs a certificate from us-east-1, so its stacks and these roles are there." }] },
      Website: { Assertions: [{ Assert: { "Fn::Or": [{ "Fn::Equals": [ref("SiteDistribution"), ""] }, filled("SiteHeaders")] }, AssertDescription: "Fill in SiteHeaders, the policy for the website's headers. infra/deploys/README.md says where it is." }] },
      Zone: { Assertions: [{ Assert: { "Fn::Or": [{ "Fn::And": [{ "Fn::Equals": [ref("DemoHost"), ""] }, { "Fn::Equals": [ref("HostedHost"), ""] }] }, filled("Zone")] }, AssertDescription: "Fill in Zone, the zone the addresses are in." }] },
    },
    Conditions: {
      MakesProvider: { "Fn::Equals": [ref("MakeProvider"), "yes"] },
      HasWebsite: filled("SiteDistribution"),
      HasReleases: { "Fn::Equals": [ref("Releases"), "yes"] },
      ...perStage(({ id, making }, stage) => ({
        [`Has${id}`]: filled(`${id}Host`), [`${id}HasGateway`]: filled(`${id}Gateway`), [`${id}HasSecret`]: filled(`${id}Secret`), [making]: { "Fn::Equals": [ref("Making"), stage] },
      })),
    },
    Resources: {
      Provider: { Type: "AWS::IAM::OIDCProvider", Condition: "MakesProvider", DeletionPolicy: "Retain", UpdateReplacePolicy: "Retain", Properties: { Url: `https://${GITHUB}`, ClientIdList: ["sts.amazonaws.com"] } },
      Website: role("HasWebsite", "website-github", "GitHub puts the website up with this.", { AssumeRolePolicyDocument: trust("website"), Policies: [{ PolicyName: "website", PolicyDocument: website }] }),
      Publisher: role("HasReleases", "releases-github", "GitHub adds the template of a release with this.", { AssumeRolePolicyDocument: trust("releases"), Policies: [{ PolicyName: "releases", PolicyDocument: publisher }] }),
      ...perStage(({ id, name }, stage) => ({
        [id]: role(`Has${id}`, `${stage}-github`, `GitHub starts deploys of ${name} with this.`, { MaxSessionDuration: 7200, AssumeRolePolicyDocument: trust(stage), Policies: [{ PolicyName: "start", PolicyDocument: starter(stage) }] }),
        [`${id}Service`]: role(`Has${id}`, `${stage}-service`, `CloudFormation makes ${name} with this.`, {
          PermissionsBoundary: ref(`${id}Limit`), AssumeRolePolicyDocument: policy({ Effect: "Allow", Principal: { Service: "cloudformation.amazonaws.com" }, Action: "sts:AssumeRole", Condition: { StringEquals: { "aws:SourceAccount": ref("AWS::AccountId") } } }),
          ManagedPolicyArns: [ref(`${id}Limit`)],
        }),
        [`${id}Limit`]: limit(`Has${id}`, `${stage}-service-limit`, `What the service role of ${name} may do, and the most it can.`, service(stage)),
        [`${id}Parts`]: limit(`Has${id}`, `${stage}-parts-limit`, `The most any role inside ${name} can do.`, partsLimit(stage)),
      })),
    },
    Outputs: {
      WebsiteRole: { Condition: "HasWebsite", Description: "AWS_ROLE in the environment website", Value: { "Fn::GetAtt": ["Website", "Arn"] } },
      ReleasesRole: { Condition: "HasReleases", Description: "AWS_ROLE in the environment releases", Value: { "Fn::GetAtt": ["Publisher", "Arn"] } },
      ...perStage(({ id }, stage) => ({
        [`${id}Role`]: { Condition: `Has${id}`, Description: `AWS_ROLE in the environment ${stage}`, Value: { "Fn::GetAtt": [id, "Arn"] } },
        [`${id}ServiceRole`]: { Condition: `Has${id}`, Description: `HARBOR_SERVICE_ROLE in the environment ${stage}`, Value: { "Fn::GetAtt": [`${id}Service`, "Arn"] } },
        [`${id}Boundary`]: { Condition: `Has${id}`, Description: `HARBOR_BOUNDARY in the environment ${stage}`, Value: ref(`${id}Parts`) },
      })),
    },
  };
}

/**
 * Plain YAML. What fits on a line is on one line, and text is written as JSON, which YAML reads the same way.
 * CloudFormation takes a file of 51,200 bytes, so its functions of one text are written in their short form,
 * and a list stands level with its key.
 */
export function yaml(value, indent = "") {
  const plain = (v) => typeof v === "string" && /^[A-Za-z][A-Za-z0-9 ]*$/.test(v) && !/^(yes|no|on|off|true|false|null|y|n)$/i.test(v);
  const short = (v) => {
    const [[name, text] = [], ...more] = v && typeof v === "object" && !Array.isArray(v) ? Object.entries(v) : [];
    return !more.length && ["Ref", "Fn::Sub"].includes(name) && typeof text === "string" && `!${name.replace("Fn::", "")} ${JSON.stringify(text)}`;
  };
  const flow = (v) => {
    if (Array.isArray(v)) return `[${v.map(flow).join(", ")}]`;
    if (short(v)) return short(v);
    if (v && typeof v === "object") return `{ ${Object.entries(v).map(([k, x]) => `${plain(k) ? k : JSON.stringify(k)}: ${flow(x)}`).join(", ")} }`;
    return plain(v) ? v : JSON.stringify(v);
  };
  const fits = (v) => v === null || typeof v !== "object" || flow(v).length + indent.length < 190;
  if (Array.isArray(value)) return value.map((v) => (fits(v) ? `${indent}- ${flow(v)}\n` : `${indent}- ${yaml(v, `${indent}  `).trimStart()}`)).join("");
  return Object.entries(value).map(([k, v]) => `${indent}${plain(k) ? k : JSON.stringify(k)}:${fits(v) ? ` ${flow(v)}\n` : `\n${yaml(v, Array.isArray(v) ? indent : `${indent}  `)}`}`).join("");
}
