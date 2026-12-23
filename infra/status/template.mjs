/**
 * The page that says how a Harbor is doing, in a stack of its own: a bucket, CloudFront in front of it, and one
 * small function that looks from outside each minute. Nothing in it belongs to Harbor's own stack or uses its
 * database, so the page stays there when Harbor does not.
 */
import { readFileSync } from "node:fs";
import { allow, assumedBy, att, iam, policy, ref, sub, when } from "../lib/names.mjs";

const text = (Description, rest = {}) => ({ Type: "String", Default: "", Description, ...rest });
const HOST = "^$|^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\\.)+[a-z]{2,63}$";
const NAME = "${AWS::StackName}";
const GITHUB = "token.actions.githubusercontent.com";
const filled = (name) => ({ "Fn::Not": [{ "Fn::Equals": [ref(name), ""] }] });
const both = (...conditions) => ({ "Fn::And": conditions.map((Condition) => ({ Condition })) });
// AWS's own caching rule that follows what each file says about itself.
const CACHING_OPTIMIZED = "658327ea-f89d-4fab-a63d-7e88639e58f6";

export function template() {
  const code = readFileSync(new URL("check.py", import.meta.url), "utf8");
  const there = `arn:\${AWS::Partition}:lambda:\${InstallRegion}:\${AWS::AccountId}:function:\${Install}`;
  return {
    AWSTemplateFormatVersion: "2010-09-09",
    Description: "Says how a Harbor is doing. Apart from Harbor, so that it works when Harbor does not.",
    Parameters: {
      Watch: text("The address of the Harbor to look at, such as harbor.example.com.", { Default: undefined, AllowedPattern: HOST.slice(3) }),
      Hostname: text("The page's own address, such as status.example.com. Without one it has an address of CloudFront.", { AllowedPattern: HOST }),
      HostedZone: text("The Route 53 zone of that address."),
      Install: text("The name of Harbor's stack in this account, such as harbor-prod, to also show payments. Empty shows only what can be seen from outside.", { AllowedPattern: "^$|^harbor-[a-z][a-z0-9]{0,14}$" }),
      InstallRegion: text("The region of that stack.", { Default: "us-east-1" }),
      Mails: text("Whether that Harbor sends its own emails, as a server with many teams does.", { Default: "no", AllowedValues: ["yes", "no"] }),
      Club: text("The id of a club whose schedule is read each minute. It needs a key that may only do that: infra/status/README.md.", { AllowedPattern: "^$|^[0-9a-f-]{36}$" }),
      ClubHost: text("The address of that club's Harbor, when it is not the same as Watch.", { AllowedPattern: HOST }),
      GitHubSubject: text("Which GitHub job may write about incidents, such as repo:owner/repository:environment:status. The account has to know GitHub already."),
    },
    Conditions: {
      HasInstall: filled("Install"), HasClub: filled("Club"), FromGitHub: filled("GitHubSubject"), Named: filled("Hostname"), HasZone: filled("HostedZone"), HasName: both("Named", "HasZone"),
    },
    Resources: {
      Files: {
        Type: "AWS::S3::Bucket", DeletionPolicy: "RetainExceptOnCreate", UpdateReplacePolicy: "Retain",
        Properties: {
          PublicAccessBlockConfiguration: { BlockPublicAcls: true, BlockPublicPolicy: true, IgnorePublicAcls: true, RestrictPublicBuckets: true },
          BucketEncryption: { ServerSideEncryptionConfiguration: [{ ServerSideEncryptionByDefault: { SSEAlgorithm: "AES256" } }] },
        },
      },
      FilesPolicy: { Type: "AWS::S3::BucketPolicy", Properties: { Bucket: ref("Files"), PolicyDocument: policy(
        { Effect: "Allow", Principal: { Service: "cloudfront.amazonaws.com" }, Action: "s3:GetObject", Resource: sub("${Files.Arn}/*"), Condition: { StringEquals: { "AWS:SourceArn": sub("arn:${AWS::Partition}:cloudfront::${AWS::AccountId}:distribution/${Edge}") } } },
        { Effect: "Deny", Principal: "*", Action: "s3:*", Resource: [att("Files"), sub("${Files.Arn}/*")], Condition: { Bool: { "aws:SecureTransport": "false" } } },
      ) } },
      Door: { Type: "AWS::CloudFront::OriginAccessControl", Properties: { OriginAccessControlConfig: { Name: sub(NAME), OriginAccessControlOriginType: "s3", SigningBehavior: "always", SigningProtocol: "sigv4" } } },
      Headers: { Type: "AWS::CloudFront::ResponseHeadersPolicy", Properties: { ResponseHeadersPolicyConfig: { Name: sub(NAME), SecurityHeadersConfig: {
        ContentSecurityPolicy: { Override: true, ContentSecurityPolicy: "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'" },
        ContentTypeOptions: { Override: true }, ReferrerPolicy: { Override: true, ReferrerPolicy: "no-referrer" }, StrictTransportSecurity: { Override: true, AccessControlMaxAgeSec: 31536000 },
      } } } },
      Certificate: { Type: "AWS::CertificateManager::Certificate", Condition: "HasName", Properties: { DomainName: ref("Hostname"), ValidationMethod: "DNS", DomainValidationOptions: [{ DomainName: ref("Hostname"), HostedZoneId: ref("HostedZone") }] } },
      Edge: { Type: "AWS::CloudFront::Distribution", Properties: { DistributionConfig: {
        Enabled: true, HttpVersion: "http2and3", IPV6Enabled: true, PriceClass: "PriceClass_100", DefaultRootObject: "index.html", Comment: "How Harbor is doing",
        Aliases: when("HasName", [ref("Hostname")]), ViewerCertificate: when("HasName", { AcmCertificateArn: ref("Certificate"), SslSupportMethod: "sni-only", MinimumProtocolVersion: "TLSv1.2_2021" }),
        Origins: [{ Id: "files", DomainName: att("Files", "RegionalDomainName"), OriginAccessControlId: ref("Door"), S3OriginConfig: { OriginAccessIdentity: "" } }],
        DefaultCacheBehavior: { TargetOriginId: "files", ViewerProtocolPolicy: "redirect-to-https", Compress: true, CachePolicyId: CACHING_OPTIMIZED, ResponseHeadersPolicyId: ref("Headers") },
      } } },
      ...Object.fromEntries(["A", "AAAA"].map((Type) => [`Record${Type}`, { Type: "AWS::Route53::RecordSet", Condition: "HasName", Properties: { HostedZoneId: ref("HostedZone"), Name: ref("Hostname"), Type, AliasTarget: { DNSName: att("Edge", "DomainName"), HostedZoneId: "Z2FDTNDATAQYW2" } } }])),

      Log: { Type: "AWS::Logs::LogGroup", Properties: { LogGroupName: sub(`/aws/lambda/${NAME}`), RetentionInDays: 30 } },
      CheckRole: { Type: "AWS::IAM::Role", Properties: { AssumeRolePolicyDocument: assumedBy("lambda.amazonaws.com"), Policies: [
        { PolicyName: "own", PolicyDocument: policy(
          allow(["logs:CreateLogStream", "logs:PutLogEvents"], att("Log")),
          allow(["s3:GetObject", "s3:PutObject"], sub("${Files.Arn}/state.json")),
          // Without this, S3 says "not allowed" about a file that is not there yet.
          allow("s3:ListBucket", att("Files")),
        ) },
        when("HasClub", { PolicyName: "club", PolicyDocument: policy(allow("ssm:GetParameter", `arn:\${AWS::Partition}:ssm:\${AWS::Region}:\${AWS::AccountId}:parameter/${NAME}/key`)) }),
        when("HasInstall", { PolicyName: "install", PolicyDocument: policy(
          // Only whether they are there. It can neither start them nor read what they hold.
          allow("lambda:GetFunctionConfiguration", [`${there}-payments`, `${there}-mailer`]),
          allow(["cloudwatch:DescribeAlarms", "ses:GetAccount"], "*"),
        ) }),
      ] } },
      Check: { Type: "AWS::Lambda::Function", Properties: {
        FunctionName: sub(NAME), Description: "Looks at Harbor from outside and writes down what it saw.", Runtime: "python3.13", Handler: "index.handler", Architectures: ["arm64"], MemorySize: 256, Timeout: 58,
        Role: att("CheckRole"), LoggingConfig: { LogGroup: ref("Log") }, Code: { ZipFile: code },
        Environment: { Variables: {
          BUCKET: ref("Files"), WATCH: ref("Watch"), REGION: ref("InstallRegion"), INSTALL: ref("Install"), MAILS: ref("Mails"),
          CLUB: ref("Club"), CLUB_HOST: ref("ClubHost"), KEY: when("HasClub", sub(`/${NAME}/key`)),
        } },
      } },
      // A look that was missed is not made up for later: it would be counted in the wrong minute.
      Once: { Type: "AWS::Lambda::EventInvokeConfig", Properties: { FunctionName: ref("Check"), Qualifier: "$LATEST", MaximumRetryAttempts: 0, MaximumEventAgeInSeconds: 60 } },
      Clock: { Type: "AWS::Events::Rule", Properties: { Description: "Once a minute.", ScheduleExpression: "rate(1 minute)", Targets: [{ Id: "it", Arn: att("Check") }] } },
      ClockAllowed: { Type: "AWS::Lambda::Permission", Properties: { FunctionName: ref("Check"), Action: "lambda:InvokeFunction", Principal: "events.amazonaws.com", SourceArn: att("Clock") } },
      Writer: { Type: "AWS::IAM::Role", Condition: "FromGitHub", Properties: {
        Description: "Writes about incidents, and nothing else.", MaxSessionDuration: 3600,
        AssumeRolePolicyDocument: policy({ Effect: "Allow", Action: "sts:AssumeRoleWithWebIdentity", Principal: { Federated: sub(iam(`oidc-provider/${GITHUB}`)) }, Condition: { StringEquals: { [`${GITHUB}:aud`]: "sts.amazonaws.com", [`${GITHUB}:sub`]: ref("GitHubSubject") } } }),
        Policies: [{ PolicyName: "incidents", PolicyDocument: policy(allow(["s3:GetObject", "s3:PutObject"], sub("${Files.Arn}/incidents.json"))) }],
      } },
    },
    Outputs: {
      Address: { Value: when("HasName", sub("https://${Hostname}"), sub("https://${Edge.DomainName}")) },
      Bucket: { Value: ref("Files") },
      Writer: { Condition: "FromGitHub", Value: att("Writer") },
    },
  };
}
