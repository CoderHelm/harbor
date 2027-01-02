/**
 * harbor.json: one stack that holds a whole install.
 *
 *   browser > CloudFront (and WAF) > API Gateway > api function > Aurora PostgreSQL
 *   api function > file in the bucket > queue > worker function > Aurora PostgreSQL
 *   api function > file in the bucket > queue > directory function > Microsoft, Okta, Google, Cognito
 *   api, worker  > file in the bucket > queue > reader function > the club's current system,
 *                  and what it read comes back as files
 *   api function > file in the bucket > queue > mailer function > Amazon SES, on a server with many teams
 *   any change   > file in the bucket > queue > relay function  > event bus
 *   a charge     > file in the bucket > queue > payments function > payment provider,
 *                  and the answer comes back as a file that starts the worker
 *   a message    > file in the bucket > queue > courier function > email or a webhook
 *   email that came back > the account's event bus > the same queue > courier function
 *
 * The api, worker and migrate functions sit in a network whose only way out is the
 * bucket. The directory, reader, relay, payments, courier, helper and updater functions sit
 * outside it and cannot reach the database.
 */
import { allow, arn, assumedBy, att, bucketName, iam, NAME, policy, ref, s3, signInName, sub, tags, when } from "./names.mjs";
import { conditions, metadata, parameters, rules } from "./parameters.mjs";
import { alarms, GATEWAY } from "./alarms.mjs";
import { dashboard } from "./dashboard.mjs";
import { waitFor } from "./order.mjs";
import { where } from "./where.mjs";
import { access, awayWall, ifMany, isKeeper, makesPools, PEOPLE, updateRole } from "./access.mjs";

const POSTGRES = "16.8";
const DAY = 86400;

/** AWS's own CloudFront policies, by the ids AWS publishes for them. */
const CACHING_DISABLED = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";
const CACHING_OPTIMIZED = "658327ea-f89d-4fab-a63d-7e88639e58f6";
const ALL_VIEWER_EXCEPT_HOST = "b689b0a8-53d0-40ab-baf2-68738e2966ac";
/** The zone every CloudFront address is in, for records that point at one. */
const CLOUDFRONT_ZONE = "Z2FDTNDATAQYW2";
/** What only this install's edge knows. Harbor answers no request without it, so nobody goes around the edge. */
const EDGE_KEY = { "Fn::Select": [2, { "Fn::Split": ["/", ref("AWS::StackId")] }] };
/** Stays the same with every update and differs for every install, so a database notices that it came to another one. Holds no account number. */
const INSTALL_ID = { "Fn::Join": ["/", ["database", EDGE_KEY]] };
/**
 * Says where a visitor calls from and which address they opened. Setting them replaces whatever the visitor sent
 * under these names. The key says that this has run, so where it is missing Harbor believes no address: at a place
 * that an update has not reached, and when an update is taken back.
 */
const SAY_ADDRESS = `function handler(event) {
  event.request.headers["x-harbor-address"] = { value: event.viewer.ip };
  event.request.headers["x-harbor-edge-ran"] = { value: "\${EdgeKey}" };
  event.request.headers["x-harbor-host"] = { value: event.request.headers.host.value };
  return event.request;
}`;
const manyOnly = { Condition: "HoldsMany" };
const oneOnly = { Condition: "HoldsOne" };
const makesDatabases = { Condition: "MakesDatabases" };
/** What a team keeps in the bucket, each under the team's own name. The program has the same list. */
const TEAM_KINDS = ["imports", "exports", "jobs", "moves", "photos", "images", "documents", "events", "outgoing", "sent", "directory/requests", "directory/answers", "directory/public",
  "reading/requests", "reading/to-deliver", "reading/answers", "reading/public", "reading/partial", "reading/replies", "reading/started", "incoming"];
/** Of these, what other functions write for it. */
const FOR_A_TEAM = ["directory/answers", "directory/public", "reading/answers", "reading/public", "reading/partial", "reading/replies", "reading/started", "incoming"];
const clubOnly = { Condition: "IsForAClub" };

/** How many requests one address may send in five minutes. */
export const FROM_ONE_ADDRESS = { all: 60000, signIn: 6000 };
/** Headers that let somebody in, or that can hold an address with a code in it. */
const SECRET_HEADERS = ["authorization", "cookie", "referer", "x-api-key", "x-harbor-key", "x-harbor-link", "x-harbor-machine", "x-harbor-pair", "x-harbor-pass"];

export function template({ version, files, source, helper, updater, mailer }) {
  const out = {};
  const add = (id, Type, Properties, rest = {}) => { out[id] = { Type, ...rest, Properties }; };
  const program = files["harbor.zip"];
  const programKey = `${version}/harbor.zip`;
  // Fn::Sub with the address filled in, since it depends on whether there is a host name.
  const withAddress = (text) => ({ "Fn::Sub": [text, { Address: when("HasHostname", ref("Hostname"), att("Edge", "DomainName")) }] });

  // ------------------------------------------------------------------ buckets
  const locked = {
    PublicAccessBlockConfiguration: { BlockPublicAcls: true, BlockPublicPolicy: true, IgnorePublicAcls: true, RestrictPublicBuckets: true },
    OwnershipControls: { Rules: [{ ObjectOwnership: "BucketOwnerEnforced" }] },
    BucketEncryption: { ServerSideEncryptionConfiguration: [{ ServerSideEncryptionByDefault: { SSEAlgorithm: "AES256" } }] },
    Tags: tags,
  };
  const tlsOnly = (kind) => ({
    Bucket: sub(bucketName(kind)),
    PolicyDocument: policy({
      Effect: "Deny", Principal: "*", Action: "s3:*", Resource: [sub(s3(kind)), sub(s3(kind, "/*"))], Condition: { Bool: { "aws:SecureTransport": "false" } },
    }),
  });
  add("ReleaseBucket", "AWS::S3::Bucket", { BucketName: sub(bucketName("release")), ...locked });
  add("ReleaseBucketPolicy", "AWS::S3::BucketPolicy", tlsOnly("release"), { DependsOn: "ReleaseBucket" });
  const expire = (Id, Prefix, ExpirationInDays) => ({ Id, Prefix, ExpirationInDays, Status: "Enabled" });
  add("Files", "AWS::S3::Bucket", {
    BucketName: sub(bucketName("files")), ...locked,
    LifecycleConfiguration: { Rules: [
      expire("uploads", "imports/", when("IsDemo", 1, 9)), expire("exports", "exports/", when("IsDemo", 1, 2)), expire("jobs", "jobs/", 15), expire("requests", "updates/requests/", 15), expire("demo", "hosted/", 2), expire("payments", "payments/", 15), expire("notices", "notices/", 30), expire("outgoing", "outgoing/", 15), expire("sent", "sent/", 30),
      expire("directory-requests", "directory/requests/", 1), expire("directory-answers", "directory/answers/", 1),
      // Deliveries nobody took hold people's data, and the other system still has it.
      expire("reading-requests", "reading/requests/", 1), expire("reading-answers", "reading/answers/", 1), expire("reading-parts", "reading/partial/", 1), expire("errands", "reading/to-deliver/", 1), expire("replies", "reading/replies/", 1), expire("begun", "reading/started/", 2), expire("incoming", "incoming/", 15),
      ifMany(expire("mail", "mail/", 1)),
      // The program throws copies of teams away after 30 days. This is for what it lost sight of.
      ifMany(expire("copies", "copies/data/", 60)),
      { Id: "old-events", Prefix: "events/", Status: "Enabled", Transitions: [{ StorageClass: "STANDARD_IA", TransitionInDays: 60 }] },
      { Id: "unfinished", Status: "Enabled", AbortIncompleteMultipartUpload: { DaysAfterInitiation: 2 } },
    ] },
    // An upload needs a signed address that only a signed in person is given. This only lets a page use one.
    CorsConfiguration: { CorsRules: [{ AllowedMethods: ["PUT"], AllowedOrigins: ["https://*"], AllowedHeaders: ["content-type"], MaxAge: 3000 }] },
    NotificationConfiguration: {
      QueueConfigurations: [["jobs/", "Jobs"], ["events/", "Events"], ["outgoing/", "Outgoing"], ["updates/requests/", "UpdateRequests"], ["directory/requests/", "DirectoryRequests"], ["reading/requests/", "ReaderRequests"], ["reading/to-deliver/", "Errands"], ["hosted/", "Hosted", "MakesDatabases"], ["mail/requests/", "Mail", "HoldsMany"], ["payments/asks/", "Payments", "IsForAClub"]].map(([prefix, queue, only]) => {
        const one = { Event: "s3:ObjectCreated:*", Queue: att(queue), Filter: { S3Key: { Rules: [{ Name: "prefix", Value: prefix }] } } };
        // S3 tries the queue at once, so its policy has to be there. A thing that is not in every
        // install cannot be in DependsOn, and naming it here does the same.
        return only ? when(only, { ...one, Queue: { "Fn::Select": [0, [att(queue), ref(`${queue}Policy`)]] } }) : one;
      }),
    },
  }, { DependsOn: ["JobsPolicy", "EventsPolicy", "OutgoingPolicy", "UpdateRequestsPolicy", "DirectoryRequestsPolicy", "ReaderRequestsPolicy", "ErrandsPolicy"], DeletionPolicy: "RetainExceptOnCreate", UpdateReplacePolicy: "Retain" });
  add("FilesPolicy", "AWS::S3::BucketPolicy", tlsOnly("files"), { DependsOn: "Files", DeletionPolicy: "RetainExceptOnCreate", UpdateReplacePolicy: "Retain" });

  // Signed papers and the seals over the audit log. The storage itself lets nobody change one, or delete one
  // before the day it was stored with, so this bucket also stays when the stack is deleted.
  add("Kept", "AWS::S3::Bucket", {
    BucketName: sub(bucketName("kept")), ...locked, ObjectLockEnabled: true, VersioningConfiguration: { Status: "Enabled" },
  }, { DeletionPolicy: "RetainExceptOnCreate", UpdateReplacePolicy: "Retain" });
  // Nobody sets the day of a paper aside, whatever their own rights say. Where teams are, only the program that deletes
  // a team for good may. Nothing in a stack needs it to be deleted, since the bucket stays.
  const keptUntilItsDay = {
    Effect: "Deny", Principal: "*", Action: "s3:BypassGovernanceRetention", Resource: sub(s3("kept", "/*")),
    Condition: ifMany({ ArnNotEquals: isKeeper.Condition.ArnEquals }),
  };
  const keptPolicy = tlsOnly("kept");
  keptPolicy.PolicyDocument.Statement.push(keptUntilItsDay);
  add("KeptPolicy", "AWS::S3::BucketPolicy", keptPolicy, { DependsOn: "Kept", DeletionPolicy: "RetainExceptOnCreate", UpdateReplacePolicy: "Retain" });

  // ------------------------------------------------------------------- queues
  const queue = (id, name, visible, tries, rest = {}, more = []) => {
    add(`${id}Holding`, "AWS::SQS::Queue", { QueueName: sub(`${NAME}-${name}-holding`), MessageRetentionPeriod: 14 * DAY, SqsManagedSseEnabled: true, Tags: tags }, rest);
    add(id, "AWS::SQS::Queue", {
      QueueName: sub(`${NAME}-${name}`), VisibilityTimeout: visible, MessageRetentionPeriod: 4 * DAY, SqsManagedSseEnabled: true,
      RedrivePolicy: { deadLetterTargetArn: att(`${id}Holding`), maxReceiveCount: tries }, Tags: tags,
    }, rest);
    add(`${id}Policy`, "AWS::SQS::QueuePolicy", {
      Queues: [ref(id)],
      PolicyDocument: policy({
        Effect: "Allow", Principal: { Service: "s3.amazonaws.com" }, Action: "sqs:SendMessage", Resource: att(id),
        Condition: { ArnEquals: { "aws:SourceArn": sub(s3("files")) }, StringEquals: { "aws:SourceAccount": ref("AWS::AccountId") } },
      }, ...more),
    }, rest);
  };
  queue("Jobs", "jobs", 960, 3);
  queue("Events", "events", 360, 5);
  // A wake file rests here until something is due. It is announced anew before it counts as late.
  queue("Outgoing", "outgoing", 180, 10, {}, [{
    Effect: "Allow", Principal: { Service: "events.amazonaws.com" }, Action: "sqs:SendMessage", Resource: att("Outgoing"),
    Condition: { ArnEquals: { "aws:SourceArn": sub(arn("events", `rule/${NAME}-mail`)) } },
  }]);
  queue("UpdateRequests", "update-requests", 960, 2);
  queue("Hosted", "hosted", 960, 3, makesDatabases);
  queue("Mail", "mail", 180, 5, manyOnly);
  queue("Payments", "payments", 360, 5, clubOnly);
  queue("DirectoryRequests", "directory-requests", 180, 3);
  queue("ReaderRequests", "reader-requests", 960, 2);
  queue("Errands", "errands", 90, 3);
  add("Alerts", "AWS::SNS::Topic", { TopicName: sub(`${NAME}-alerts`), Subscription: [{ Protocol: "email", Endpoint: ref("AdminEmail") }], Tags: tags });
  add("Bus", "AWS::Events::EventBus", { Name: sub(NAME), Tags: tags });
  // What came back of the email this install sent. Amazon SES tells it to the account's own bus.
  add("MailSet", "AWS::SES::ConfigurationSet", { Name: sub(NAME), ReputationOptions: { ReputationMetricsEnabled: true }, DeliveryOptions: { TlsPolicy: "OPTIONAL" } });
  add("MailWord", "AWS::SES::ConfigurationSetEventDestination", {
    ConfigurationSetName: ref("MailSet"),
    EventDestination: { Name: "came-back", Enabled: true, MatchingEventTypes: ["bounce", "complaint"], EventBridgeDestination: { EventBusArn: sub(arn("events", "event-bus/default")) } },
  });
  add("MailRule", "AWS::Events::Rule", {
    Name: sub(`${NAME}-mail`), EventPattern: { source: ["aws.ses"], detail: { eventType: ["Bounce", "Complaint"], mail: { tags: { "ses:configuration-set": [sub(NAME)] } } } },
    Targets: [{ Id: "courier", Arn: att("Outgoing") }],
  }, { DependsOn: "OutgoingPolicy" });

  // ------------------------------------------------------------------ network
  add("Network", "AWS::EC2::VPC", { CidrBlock: "10.46.0.0/22", EnableDnsSupport: true, EnableDnsHostnames: true, Tags: [...tags, { Key: "Name", Value: sub(NAME) }] });
  add("Routes", "AWS::EC2::RouteTable", { VpcId: ref("Network"), Tags: tags });
  const zones = [0, 1];
  for (const n of zones) {
    add(`Subnet${n + 1}`, "AWS::EC2::Subnet", {
      VpcId: ref("Network"), CidrBlock: `10.46.${n}.0/24`, AvailabilityZone: { "Fn::Select": [n, { "Fn::GetAZs": "" }] }, MapPublicIpOnLaunch: false,
      Tags: [...tags, { Key: "Name", Value: sub(`${NAME}-${n + 1}`) }],
    });
    add(`Subnet${n + 1}Routes`, "AWS::EC2::SubnetRouteTableAssociation", { SubnetId: ref(`Subnet${n + 1}`), RouteTableId: ref("Routes") });
  }
  const subnets = zones.map((n) => ref(`Subnet${n + 1}`));
  // The one way out of the network, and it leads only to this install's files.
  add("BucketDoor", "AWS::EC2::VPCEndpoint", {
    VpcId: ref("Network"), VpcEndpointType: "Gateway", ServiceName: sub("com.amazonaws.${AWS::Region}.s3"), RouteTableIds: [ref("Routes")], Tags: tags,
    PolicyDocument: policy({ Effect: "Allow", Principal: "*", Action: ["s3:GetObject", "s3:PutObject", "s3:DeleteObject", "s3:ListBucket"], Resource: [sub(s3("files")), sub(s3("files", "/*"))] },
      { Effect: "Allow", Principal: "*", Action: ["s3:GetObject", "s3:PutObject", "s3:PutObjectRetention", "s3:DeleteObject", "s3:DeleteObjectVersion", "s3:ListBucket", "s3:ListBucketVersions"], Resource: [sub(s3("kept")), sub(s3("kept", "/*"))] },
      ifMany({ Effect: "Allow", Principal: "*", Action: "s3:BypassGovernanceRetention", Resource: sub(s3("kept", "/kept/*")), ...isKeeper })),
  });
  add("FunctionGroup", "AWS::EC2::SecurityGroup", {
    GroupDescription: "Harbor functions", VpcId: ref("Network"), Tags: tags,
    SecurityGroupEgress: [{ IpProtocol: "tcp", FromPort: 443, ToPort: 443, CidrIp: "0.0.0.0/0", Description: "The bucket. No other route exists" }],
  });
  // The functions put on the credentials of one team here. The door leads to that one role and to nothing else.
  add("TeamDoorGroup", "AWS::EC2::SecurityGroup", {
    GroupDescription: "Harbor door to the credentials of teams", VpcId: ref("Network"), Tags: tags,
    SecurityGroupIngress: [{ IpProtocol: "tcp", FromPort: 443, ToPort: 443, SourceSecurityGroupId: att("FunctionGroup", "GroupId") }],
    SecurityGroupEgress: [{ IpProtocol: "tcp", FromPort: 1, ToPort: 1, CidrIp: "127.0.0.1/32", Description: "Nothing" }],
  }, manyOnly);
  add("TeamDoor", "AWS::EC2::VPCEndpoint", {
    VpcId: ref("Network"), VpcEndpointType: "Interface", ServiceName: sub("com.amazonaws.${AWS::Region}.sts"), PrivateDnsEnabled: false, SubnetIds: subnets, SecurityGroupIds: [att("TeamDoorGroup", "GroupId")], Tags: tags,
    PolicyDocument: policy({ Effect: "Allow", Principal: "*", Action: "sts:AssumeRole", Resource: att("TeamFilesRole") }),
  }, manyOnly);
  add("DatabaseGroup", "AWS::EC2::SecurityGroup", {
    GroupDescription: "Harbor database", VpcId: ref("Network"), Tags: tags,
    SecurityGroupEgress: [{ IpProtocol: "tcp", FromPort: 1, ToPort: 1, CidrIp: "127.0.0.1/32", Description: "Nothing" }],
  });
  add("FunctionsToDatabase", "AWS::EC2::SecurityGroupEgress", { GroupId: att("FunctionGroup", "GroupId"), DestinationSecurityGroupId: att("DatabaseGroup", "GroupId"), IpProtocol: "tcp", FromPort: 5432, ToPort: 5432 });
  add("DatabaseFromFunctions", "AWS::EC2::SecurityGroupIngress", { GroupId: att("DatabaseGroup", "GroupId"), SourceSecurityGroupId: att("FunctionGroup", "GroupId"), IpProtocol: "tcp", FromPort: 5432, ToPort: 5432 });

  // A network of its own for the reader, only while it needs one address that never changes. Nothing else is
  // in it, and it has no road to the network of the database.
  const fixed = { Condition: "HasReaderAddress" };
  const named = (name) => [...tags, { Key: "Name", Value: sub(`${NAME}-reader${name}`) }];
  add("ReaderNetwork", "AWS::EC2::VPC", { CidrBlock: "10.47.0.0/24", EnableDnsSupport: true, EnableDnsHostnames: true, Tags: named("") }, fixed);
  add("ReaderGateway", "AWS::EC2::InternetGateway", { Tags: named("") }, fixed);
  add("ReaderGatewayAttached", "AWS::EC2::VPCGatewayAttachment", { VpcId: ref("ReaderNetwork"), InternetGatewayId: ref("ReaderGateway") }, fixed);
  for (const [part, block] of [["Edge", "10.47.0.0/26"], ["Inner", "10.47.0.64/26"]]) {
    add(`Reader${part}Subnet`, "AWS::EC2::Subnet", { VpcId: ref("ReaderNetwork"), CidrBlock: block, AvailabilityZone: { "Fn::Select": [0, { "Fn::GetAZs": "" }] }, MapPublicIpOnLaunch: false, Tags: named(`-${part.toLowerCase()}`) }, fixed);
    add(`Reader${part}Routes`, "AWS::EC2::RouteTable", { VpcId: ref("ReaderNetwork"), Tags: named(`-${part.toLowerCase()}`) }, fixed);
    add(`Reader${part}Uses`, "AWS::EC2::SubnetRouteTableAssociation", { SubnetId: ref(`Reader${part}Subnet`), RouteTableId: ref(`Reader${part}Routes`) }, fixed);
  }
  add("ReaderIp", "AWS::EC2::EIP", { Domain: "vpc", Tags: named("") }, { ...fixed, DependsOn: "ReaderGatewayAttached" });
  add("ReaderNat", "AWS::EC2::NatGateway", { SubnetId: ref("ReaderEdgeSubnet"), AllocationId: att("ReaderIp", "AllocationId"), Tags: named("") }, fixed);
  add("ReaderEdgeOut", "AWS::EC2::Route", { RouteTableId: ref("ReaderEdgeRoutes"), DestinationCidrBlock: "0.0.0.0/0", GatewayId: ref("ReaderGateway") }, { ...fixed, DependsOn: "ReaderGatewayAttached" });
  add("ReaderInnerOut", "AWS::EC2::Route", { RouteTableId: ref("ReaderInnerRoutes"), DestinationCidrBlock: "0.0.0.0/0", NatGatewayId: ref("ReaderNat") }, fixed);
  // What was read goes to the bucket here and is not counted by the NAT gateway.
  add("ReaderBucketDoor", "AWS::EC2::VPCEndpoint", {
    VpcId: ref("ReaderNetwork"), VpcEndpointType: "Gateway", ServiceName: sub("com.amazonaws.${AWS::Region}.s3"), RouteTableIds: [ref("ReaderInnerRoutes")],
    PolicyDocument: policy({ Effect: "Allow", Principal: "*", Action: ["s3:GetObject", "s3:PutObject", "s3:DeleteObject", "s3:ListBucket"], Resource: [sub(s3("files")), sub(s3("files", "/*"))] }),
  }, fixed);
  add("ReaderGroup", "AWS::EC2::SecurityGroup", {
    GroupDescription: "Harbor reader", VpcId: ref("ReaderNetwork"), Tags: tags,
    SecurityGroupEgress: [{ IpProtocol: "tcp", FromPort: 1, ToPort: 65535, CidrIp: "0.0.0.0/0", Description: "The club's current system, on whatever port it listens" }],
  }, fixed);

  // ----------------------------------------------------------------- database
  add("DatabaseSubnets", "AWS::RDS::DBSubnetGroup", { DBSubnetGroupDescription: "Harbor", SubnetIds: subnets, Tags: tags });
  // A row that is refused is not written into the database's log, only which rule refused it.
  add("DatabaseSettings", "AWS::RDS::DBClusterParameterGroup", {
    DBClusterParameterGroupName: sub(`${NAME}-postgresql${POSTGRES.split(".")[0]}`), Description: "Harbor", Family: `aurora-postgresql${POSTGRES.split(".")[0]}`, Parameters: { log_error_verbosity: "terse" }, Tags: tags,
  });
  add("Database", "AWS::RDS::DBCluster", {
    DBClusterIdentifier: sub(NAME), Engine: "aurora-postgresql", EngineVersion: POSTGRES,
    DatabaseName: when("FromSnapshot", ref("AWS::NoValue"), "harbor"), SnapshotIdentifier: when("FromSnapshot", ref("RestoreFromSnapshot")),
    MasterUsername: when("FromSnapshot", ref("AWS::NoValue"), "harbor_admin"), ManageMasterUserPassword: true,
    EnableIAMDatabaseAuthentication: true, EnableHttpEndpoint: true, StorageEncrypted: true,
    ServerlessV2ScalingConfiguration: { MinCapacity: ref("DatabaseMin"), MaxCapacity: ref("DatabaseMax"), SecondsUntilAutoPause: when("Sleeps", when("IsDemo", 600, 1800)) },
    DBClusterParameterGroupName: ref("DatabaseSettings"), DBSubnetGroupName: ref("DatabaseSubnets"), VpcSecurityGroupIds: [att("DatabaseGroup", "GroupId")],
    BackupRetentionPeriod: 35, DeletionProtection: when("HoldsMany", true), CopyTagsToSnapshot: true, EnableCloudwatchLogsExports: ["postgresql"], Tags: tags,
  }, { DependsOn: "DatabaseLogDays", DeletionPolicy: "Snapshot", UpdateReplacePolicy: "Snapshot" });
  const instance = (id, name, rest = {}) => add(id, "AWS::RDS::DBInstance", {
    DBInstanceIdentifier: sub(`${NAME}-${name}`), DBClusterIdentifier: ref("Database"), DBInstanceClass: "db.serverless", Engine: "aurora-postgresql", PubliclyAccessible: false, PromotionTier: 1, Tags: tags,
  }, { DeletionPolicy: "Delete", UpdateReplacePolicy: "Delete", ...rest });
  instance("DatabaseWriter", "1");
  instance("DatabaseStandby", "2", { Condition: "HasStandby", DependsOn: "DatabaseWriter" });

  // ---------------------------------------------------------------- functions
  const boundary = when("UpdatesItself", ref("Boundary"), ref("RolesBoundary"));
  const fn = (id, name, { statements = [], inDemo, forOne, forMany, toUpdate, networked = false, vpc = networked && { SubnetIds: subnets, SecurityGroupIds: [att("FunctionGroup", "GroupId")] }, Condition, DependsOn, ...properties }) => {
    const only = Condition ? { Condition } : {};
    add(`${id}Log`, "AWS::Logs::LogGroup", { LogGroupName: sub(`/aws/lambda/${NAME}-${name}`), RetentionInDays: 90, Tags: tags }, { ...only, DeletionPolicy: "Delete", UpdateReplacePolicy: "Delete" });
    const network = ["ec2:CreateNetworkInterface", "ec2:DescribeNetworkInterfaces", "ec2:DeleteNetworkInterface", "ec2:AssignPrivateIpAddresses", "ec2:UnassignPrivateIpAddresses"];
    add(`${id}Role`, "AWS::IAM::Role", {
      RoleName: sub(`${NAME}-${name}`), PermissionsBoundary: boundary, AssumeRolePolicyDocument: assumedBy("lambda.amazonaws.com"), Tags: tags,
      Policies: [{ PolicyName: "own", PolicyDocument: policy(
        allow(["logs:CreateLogStream", "logs:PutLogEvents"], arn("logs", `log-group:/aws/lambda/${NAME}-${name}:*`)),
        // Lambda needs these to place a function in a network. The second statement keeps the function's own code from using them.
        ...(vpc ? [
          allow(network, "*"),
          { Effect: "Deny", Action: network, Resource: "*", Condition: { ArnEquals: { "lambda:SourceFunctionArn": sub(arn("lambda", `function:${NAME}-${name}`)) } } },
        ] : []),
        ...statements,
      ) },
        ...(inDemo ? [when("IsDemo", { PolicyName: "demo", PolicyDocument: policy(...inDemo) })] : []),
        ...(toUpdate ? [when("UpdatesItself", { PolicyName: "update", PolicyDocument: policy(...toUpdate) })] : []),
        ...(forOne ? [when("HoldsMany", ref("AWS::NoValue"), { PolicyName: "one", PolicyDocument: policy(...forOne) })] : []),
        ...(forMany ? [when("HoldsMany", { PolicyName: "many", PolicyDocument: policy(...forMany) })] : [])],
    }, only);
    add(id, "AWS::Lambda::Function", {
      FunctionName: sub(`${NAME}-${name}`), Role: att(`${id}Role`), LoggingConfig: { LogGroup: ref(`${id}Log`) }, Architectures: ["arm64"], Tags: tags,
      ...(vpc ? { VpcConfig: vpc } : {}),
      ...properties,
    }, { ...only, ...(DependsOn ? { DependsOn } : {}) });
  };
  const rust = (role, environment = {}) => ({
    Runtime: "provided.al2023", Handler: "bootstrap", Code: { S3Bucket: sub(bucketName("release")), S3Key: programKey },
    Environment: { Variables: { HARBOR_ROLE: role, HARBOR_LOG: "info,sqlx=warn", HARBOR_BUCKET: sub(bucketName("files")), HARBOR_KEPT: sub(bucketName("kept")), HARBOR_DEMO: ref("Demo"),
      HARBOR_HOSTING: ref("Hosting"), HARBOR_HOSTNAME: when("HoldsMany", ref("Hostname")), HARBOR_INSTALL: when("HoldsMany", sub(NAME)), HARBOR_ALARMS: when("HoldsOne", sub(NAME)), HARBOR_TEAM_FILES: when("HoldsMany", sub(TEAM_FILES)), ...environment } },
  });
  // The door's own name, which AWS gives behind the id of a zone.
  const doorName = { "Fn::Select": [1, { "Fn::Split": [":", { "Fn::Select": [0, att("TeamDoor", "DnsEntries")] }] }] };
  const python = (code, environment) => ({ Runtime: "python3.13", Handler: "index.handler", Code: { ZipFile: code }, Environment: { Variables: environment } });
  const database = (user) => ({ AWS_ENDPOINT_URL_STS: when("HoldsMany", { "Fn::Sub": ["https://${Door}", { Door: doorName }] }), HARBOR_VERSION: version, HARBOR_DB_HOST: att("Database", "Endpoint.Address"), HARBOR_DB_USER: user, HARBOR_DB_CA: "/var/task/rds.pem",
    HARBOR_INSTALL_ID: INSTALL_ID, HARBOR_FROM_SNAPSHOT: ref("RestoreFromSnapshot") });
  const connect = (user) => allow("rds-db:connect", { "Fn::Sub": [arn("rds-db", `dbuser:\${Cluster}/${user}`), { Cluster: att("Database", "DBClusterResourceId") }] });
  // On a server with many teams the functions' own roles reach no team's files. For those they put on
  // the credentials of the team, which name its own places and no other.
  const TEAM_FILES = iam(`role/${NAME}-team-files`);
  const asATeam = [connect("harbor_team_*"), allow("sts:AssumeRole", TEAM_FILES)];
  add("TeamFilesRole", "AWS::IAM::Role", {
    RoleName: sub(`${NAME}-team-files`), PermissionsBoundary: boundary, Tags: tags, Description: "Put on for one team at a time, always with a policy that names only its files.",
    AssumeRolePolicyDocument: policy({ Effect: "Allow", Principal: { AWS: ["Api", "Worker", "Keeper", "Migrate", "Operator"].map((f) => att(`${f}Role`)) }, Action: "sts:AssumeRole" }),
    Policies: [{ PolicyName: "own", PolicyDocument: policy(
      allow(["s3:GetObject", "s3:DeleteObject"], TEAM_KINDS.map((k) => s3("files", `/${k}/*`))),
      // Only the directory function and the reader write these.
      allow("s3:PutObject", TEAM_KINDS.filter((k) => !FOR_A_TEAM.includes(k)).map((k) => s3("files", `/${k}/*`))),
      // Signed papers, which the storage locks. This role cannot set that aside.
      allow(["s3:GetObject", "s3:PutObject", "s3:PutObjectRetention", "s3:DeleteObjectVersion"], s3("kept", "/kept/*")),
    ) }],
  }, manyOnly);
  // Without this, S3 says "not allowed" about a file that is not there, instead of "not there".
  const canTellMissing = allow("s3:ListBucket", [s3("files"), s3("kept")]);
  const inQueue = (id) => allow(["sqs:ReceiveMessage", "sqs:DeleteMessage", "sqs:GetQueueAttributes"], att(id));

  // Client secrets of company directories, and the key that seals what is kept elsewhere.
  const secrets = arn("ssm", `parameter/${NAME}/directory`);
  // Passwords of the databases Harbor reads, and the key that seals them on the way.
  const passwords = arn("ssm", `parameter/${NAME}/connections`);
  // AWS's own key for parameters, and only through the parameter store.
  const parameterKey = allow(["kms:Encrypt", "kms:Decrypt"], arn("kms", "key/*"), { Condition: { StringEquals: { "kms:ViaService": sub("ssm.${AWS::Region}.amazonaws.com") } } });
  // The address reads come from, once there is one.
  const readsFrom = { HARBOR_READER_ADDRESS: when("HasReaderAddress", ref("ReaderIp"), "") };

  fn("Helper", "helper", {
    ...python(helper, { NAME: sub(NAME), FILES: sub(bucketName("files")), RELEASE: sub(bucketName("release")) }), Timeout: 900, MemorySize: 512,
    statements: [
      allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], s3("release", "/*")),
      allow(["s3:ListBucket"], [s3("release"), s3("files")]),
      allow(["s3:DeleteObject"], s3("files", "/*")),
      allow(["s3:DeleteBucket"], s3("files")),
      allow("lambda:InvokeFunction", arn("lambda", `function:${NAME}-migrate`)),
      allow("rds-data:ExecuteStatement", arn("rds", `cluster:${NAME}`)),
      allow("lambda:GetAccountSettings", "*"),
      allow(["lambda:GetFunctionConcurrency", "lambda:PutFunctionConcurrency", "lambda:DeleteFunctionConcurrency"], arn("lambda", `function:${NAME}-api`)),
      allow(["ssm:GetParametersByPath", "ssm:DeleteParameters"], [secrets, `${secrets}/*`, passwords, `${passwords}/*`]),
      allow(["logs:CreateLogGroup", "logs:PutRetentionPolicy", "logs:DeleteLogGroup"], arn("logs", `log-group:/aws/rds/cluster/${NAME}/postgresql*`)),
      when("IsForAClub", allow("rds:ModifyDBCluster", arn("rds", `cluster:${NAME}`))),
      // Also while the firewall is off, since taking it away comes after that.
      ...awayWall().map((s) => when("AwayFromEdge", s)),
    ],
    forMany: [allow("lambda:InvokeFunction", arn("lambda", `function:${NAME}-helper`))],
    toUpdate: [allow("cloudformation:DescribeStacks", ref("AWS::StackId"))],
  });
  // Apart from the rest, so that the helper can already work before there is a database.
  add("HelperSecret", "AWS::IAM::RolePolicy", { RoleName: ref("HelperRole"), PolicyName: "database", PolicyDocument: policy(allow("secretsmanager:GetSecretValue", att("Database", "MasterUserSecret.SecretArn"))) });
  const custom = (id, properties, rest = {}) => add(id, `Custom::Harbor${id}`, { ServiceToken: att("Helper"), ServiceTimeout: 890, ...properties }, rest);
  // The release's files, fetched into this account and refused unless each matches its fingerprint here.
  custom("Release", { Kind: "release", Version: version, Source: source, Files: Object.entries(files).map(([name, sha256]) => ({ name, sha256 })) }, { DependsOn: ["ReleaseBucket", "HelperRole"] });
  custom("DatabaseUsers", { Kind: "database-users", Cluster: att("Database", "DBClusterArn"), Secret: att("Database", "MasterUserSecret.SecretArn"), Endpoint: att("Database", "Endpoint.Address"), Demo: ref("Demo"), Hosting: ref("Hosting") }, { DependsOn: ["DatabaseWriter", "HelperSecret"] });
  // Before anything that takes long, costs money or holds data, see lib/order.mjs. For another Stage the helper has another
  // name as well, and AWS itself refuses an update that names another function here.
  custom("Enough", { Kind: "enough", ...Object.fromEntries(["Stage", "AccountInNames", "Hosting", "RestoreFromSnapshot"].map((name) => [name, ref(name)])) }, { DependsOn: "HelperRole" });
  // RDS makes the database's log by itself and keeps it for ever, so CloudFormation cannot. Before the database, and gone after it.
  custom("DatabaseLogDays", { Kind: "log-days", Log: sub(`/aws/rds/cluster/${NAME}/postgresql`), Days: 90 }, { DependsOn: "HelperRole" });
  // How many requests fit the database and the account. Looked at again with each release and each day.
  const fit = { Kind: "room", Wanted: ref("RequestsAtOnce"), Hosting: ref("Hosting"), Demo: ref("Demo"), Min: ref("DatabaseMin"), Max: ref("DatabaseMax"), Cluster: att("Database", "DBClusterArn"), Secret: att("Database", "MasterUserSecret.SecretArn") };
  custom("Room", { ...fit, Version: version }, { DependsOn: ["Api", "DatabaseUsers"] });
  // Last, when nothing can fail any more. A server with many teams is protected from the first moment.
  custom("Protected", { Kind: "protected", Cluster: ref("Database"), Version: version }, { DependsOn: ["Room", "FirstAdmin", "Worker", "HelperRole"], ...clubOnly });
  custom("FilesEnd", { Kind: "files", Keep: ref("KeepFilesOnDelete") }, { DependsOn: ["Files", "HelperRole"] });
  custom("DirectoryEnd", { Kind: "secrets", Path: sub(`/${NAME}/directory`) }, { DependsOn: "HelperRole" });
  custom("ConnectionsEnd", { Kind: "secrets", Path: sub(`/${NAME}/connections`) }, { DependsOn: "HelperRole" });

  // Copies of the demo are databases and files, so only a demo's owner may make and remove them.
  const keeps = [canTellMissing, allow(["s3:GetObject", "s3:PutObject"], s3("files", "/demo/*")), allow("s3:DeleteObject", ["imports", "exports", "jobs", "moves", "photos", "images", "payments/demo", "reading/answers", "incoming"].map((p) => s3("files", `/${p}/*`)).concat(s3("files", "/documents/harbor_demo_*")))];
  const looksAfter = [canTellMissing, allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], s3("files", "/jobs/*")), allow("s3:PutObject", s3("files", "/mail/requests/*"))];
  // One side writes that a payment is stopped and reads whether it is being asked for, and the function that asks does the reverse.
  const stops = [allow(["s3:GetObject", "s3:PutObject"], s3("files", "/payments/stopped/*")), allow("s3:GetObject", ["asking", "asks", "answers"].map((p) => s3("files", `/payments/${p}/*`)))];
  // The books of the pretend payment provider. In a demo the copies keep them, and there is no other provider.
  const pretends = allow(["s3:GetObject", "s3:PutObject"], s3("files", "/payments/demo/*"));
  // In a demo the reader does nothing. A copy reads the invented app by itself.
  const readsPretend = allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], [s3("files", "/reading/answers/*"), s3("files", "/incoming/*")]);
  fn("Migrate", "migrate", { ...rust("migrate", database("harbor_owner")), Timeout: 890, MemorySize: 512, networked: true, statements: [connect("harbor_owner")], inDemo: keeps, forMany: [...asATeam, ...looksAfter], DependsOn: ["Release", "BucketDoor"] });
  // Runs before the new program is put in place. Database changes always work with the release before.
  // The edge comes first, so that a new program finds what the edge says and nobody shares a limit during an update.
  custom("Migration", { Kind: "migrate", Version: version, Program: program, Demo: ref("Demo"), ServiceTimeout: when("HoldsMany", 3600, 890) }, { DependsOn: ["Migrate", "DatabaseUsers", "MigrateRole", "Files", "Edge"] });

  const signInPage = "https://${SignInDomain}.auth.${AWS::Region}.amazoncognito.com";
  fn("Api", "api", {
    ...rust("api", {
      ...database("harbor_app"), ...readsFrom,
      // Seconds a page waits for a connection. A database that sleeps needs longer to wake.
      HARBOR_PATIENCE: when("Sleeps", "25", "4"),
      HARBOR_EDGE_KEY: EDGE_KEY,
      HARBOR_SIGN_UP: when("HoldsMany", ref("SignUp")), HARBOR_TERMS: when("HoldsMany", ref("Terms")),
      HARBOR_MAY_CALL: sub(`https://${bucketName("files")}.s3.\${AWS::Region}.amazonaws.com`),
      HARBOR_URL: withAddress("https://${Address}"),
      HARBOR_SIGN_IN: when("HoldsMany", "{}", withAddress(`{"password":{"authorize_url":"${signInPage}/oauth2/authorize","client_id":"\${SignInClient}",`
        + `"sign_out_url":"${signInPage}/logout?client_id=\${SignInClient}&logout_uri=https%3A%2F%2F\${Address}%2Fsign-in",`
        + `"add_passkey_url":"${signInPage}/passkeys/add?client_id=\${SignInClient}&redirect_uri=https%3A%2F%2F\${Address}%2Fsign-in"},"first_admin":"\${AdminEmail}"}`)),
    }),
    // With many teams each holds 2 connections to the main database and 2 for each of the 8 teams it served last.
    // 60 of them take 1,080 of the 1,669 that the database allows.
    // For one organization the helper sets it, because AWS refuses a limit in an account that has too little to spare.
    ReservedConcurrentExecutions: when("LimitsRequests", ref("RequestsAtOnce"), when("HoldsMany", 60)),
    Timeout: 29, MemorySize: 1024, networked: true, DependsOn: "Migration",
    inDemo: [allow("s3:PutObject", s3("files", "/hosted/*")), pretends, readsPretend],
    statements: [connect("harbor_app"), canTellMissing],
    forOne: [allow(["s3:GetObject", "s3:PutObject"], ["imports", "exports", "photos", "images", "documents"].map((p) => s3("files", `/${p}/*`))), allow("s3:DeleteObject", ["photos", "imports/images", "documents/photos", "exports"].map((p) => s3("files", `/${p}/*`))),
      // What is asked for at the desk or by a member is written down beside the database first.
      allow(["s3:GetObject", "s3:PutObject"], s3("files", "/moves/asked/*")),
      // And whoever asks looks first whether the billing runs know something that the database does not.
      allow("s3:GetObject", s3("files", "/moves/by-itself/*")),
      // A time to go on with what the current system of a club was asked. Nothing that is sent to anybody has such a name.
      allow(["s3:GetObject", "s3:PutObject"], s3("files", "/outgoing/wake-*.json")),
      allow(["s3:GetObject", "s3:PutObject", "s3:PutObjectRetention"], s3("kept", "/documents/signed/*")), allow("s3:GetObject", [s3("files", "/updates/status.json"), s3("files", "/updates/install.json")]), allow("s3:PutObject", ["jobs", "events", "updates/requests", "directory/requests", "reading/requests", "reading/to-deliver", "payments/asks"].map((p) => s3("files", `/${p}/*`))),
      allow("s3:GetObject", [s3("files", "/directory/public.json"), s3("files", "/reading/public.json")]), allow(["s3:GetObject", "s3:DeleteObject"], [s3("files", "/directory/answers/*"), s3("files", "/reading/answers/*"), s3("files", "/reading/replies/*"), s3("files", "/payments/answers/*")]), allow("s3:DeleteObject", s3("files", "/reading/partial/*")), ...stops],
    forMany: [...asATeam, allow("s3:PutObject", [s3("files", "/hosted/*"), s3("files", "/mail/requests/*")])],
  });
  // Who the emails of a server with many teams come from.
  const sender = { "Fn::Sub": ["Harbor <${From}>", { From: when("SendsFromItsName", sub("no-reply@${Hostname}"), ref("MailFrom")) }] };
  const senderDomain = when("SendsFromItsName", ref("Hostname"), { "Fn::Select": [1, { "Fn::Split": ["@", { "Fn::Sub": "${MailFrom}@" }] }] });
  const senderArn = { "Fn::Sub": [arn("ses", "identity/${Domain}"), { Domain: senderDomain }] };
  // The only function that ever holds a client secret or a pass from a directory. It cannot reach the database.
  fn("Directory", "directory", {
    ...rust("directory", {
      HARBOR_SECRETS: sub(`/${NAME}/directory`), HARBOR_POOL: when("HoldsOne", ref("People")),
      HARBOR_MAIL_FROM: when("HoldsMany", sender), HARBOR_MAIL_ARN: when("HoldsMany", senderArn),
      HARBOR_PASSWORD_PAGE: when("HoldsOne", sub(`{"kind":"password","issuer":"https://cognito-idp.\${AWS::Region}.amazonaws.com/\${People}","client_id":"\${SignInClient}",`
        + `"authorize_url":"${signInPage}/oauth2/authorize","token_url":"${signInPage}/oauth2/token","keys_url":"https://cognito-idp.\${AWS::Region}.amazonaws.com/\${People}/.well-known/jwks.json"}`)),
    }),
    Timeout: 30, MemorySize: 512, DependsOn: "Release",
    statements: [
      inQueue("DirectoryRequests"), canTellMissing, allow(["s3:GetObject", "s3:DeleteObject"], s3("files", "/directory/requests/*")),
      allow("s3:PutObject", [s3("files", "/directory/answers/*"), s3("files", "/directory/public.json"), ifMany(sub(s3("files", "/directory/public/*")))]),
      allow(["ssm:GetParameter", "ssm:PutParameter", "ssm:DeleteParameter"], `${secrets}/*`),
      parameterKey,
    ],
    forOne: [allow(PEOPLE, att("People"))],
    forMany: [...makesPools(), allow("ssm:GetParametersByPath", `${secrets}/teams/*`)],
  });
  // The only function that reads the database of a club's current system, and the only one that holds the password for it.
  // It cannot reach Harbor's own database. What it reads it can only hand over, and not look at again.
  fn("Reader", "reader", {
    ...rust("reader", { HARBOR_SECRETS: sub(`/${NAME}/connections`) }), Timeout: 900, MemorySize: 1024, DependsOn: "Release",
    vpc: when("HasReaderAddress", { SubnetIds: [ref("ReaderInnerSubnet")], SecurityGroupIds: [att("ReaderGroup", "GroupId")] }, ref("AWS::NoValue")),
    statements: [
      inQueue("ReaderRequests"), canTellMissing, allow(["s3:GetObject", "s3:DeleteObject"], s3("files", "/reading/requests/*")),
      allow("s3:PutObject", [s3("files", "/reading/answers/*"), s3("files", "/reading/public.json"), ifMany(sub(s3("files", "/reading/public/*"))), s3("files", "/incoming/*")]),
      allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], s3("files", "/reading/partial/*")),
      allow(["ssm:GetParameter", "ssm:PutParameter", "ssm:DeleteParameter"], `${passwords}/*`), parameterKey,
    ],
    forMany: [allow("ssm:GetParametersByPath", `${passwords}/teams/*`)],
  });
  // Carries what people do in Harbor to a club's current system, from the same address and with the same key as the reader.
  // It writes down that it began before it sends anything, so that a request that comes twice is sent once.
  fn("Carrier", "carrier", {
    ...rust("carrier", { HARBOR_SECRETS: sub(`/${NAME}/connections`) }), Timeout: 45, MemorySize: 512, DependsOn: "Release",
    vpc: when("HasReaderAddress", { SubnetIds: [ref("ReaderInnerSubnet")], SecurityGroupIds: [att("ReaderGroup", "GroupId")] }, ref("AWS::NoValue")),
    statements: [
      inQueue("Errands"), canTellMissing, allow(["s3:GetObject", "s3:DeleteObject"], s3("files", "/reading/to-deliver/*")),
      allow("s3:PutObject", [s3("files", "/reading/replies/*"), s3("files", "/reading/started/*"), s3("files", "/jobs/*")]),
      allow("ssm:GetParameter", `${passwords}/*`), { ...parameterKey, Action: "kms:Decrypt" },
    ],
  });
  fn("Keeper", "keeper", {
    ...rust("keeper", database("harbor_owner")), ...makesDatabases, Timeout: 900, MemorySize: 1024, networked: true, DependsOn: "Migration",
    statements: [connect("harbor_owner"), inQueue("Hosted")], inDemo: keeps,
    // The only program that reaches the copies of teams.
    forMany: [...asATeam, ...looksAfter, allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], s3("files", "/copies/*")),
      // The papers of a team that is deleted for good go with it, also those that are locked until a later day.
      allow("s3:ListBucketVersions", s3("kept")), allow(["s3:DeleteObjectVersion", "s3:BypassGovernanceRetention"], s3("kept", "/kept/*")),
      // A server that AWS brought back as it was at some second. It has another id, and only this network can reach it.
      allow("rds-db:connect", arn("rds-db", "dbuser:*/harbor_owner"))],
  });
  fn("Worker", "worker", {
    ...rust("worker", { ...database("harbor_app"), ...readsFrom }), Timeout: 900, MemorySize: 3008, networked: true, DependsOn: "Migration", inDemo: [pretends, readsPretend],
    statements: [connect("harbor_app"), canTellMissing, inQueue("Jobs"), allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], s3("files", "/jobs/*"))],
    forOne: [allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], ["imports", "exports", "incoming"].map((p) => s3("files", `/${p}/*`))), allow(["s3:GetObject", "s3:PutObject"], s3("files", "/moves/*")), allow("s3:PutObject", [s3("files", "/events/*"), s3("files", "/payments/asks/*")]), allow(["s3:GetObject", "s3:DeleteObject"], s3("files", "/payments/answers/*")),
      // It asks for the next read, and has the address taken away when nothing needs it any more.
      allow("s3:PutObject", [s3("files", "/reading/requests/*"), s3("files", "/reading/to-deliver/*"), s3("files", "/updates/requests/*")]), allow(["s3:GetObject", "s3:DeleteObject"], [s3("files", "/reading/answers/*"), s3("files", "/reading/replies/*")]), allow("s3:DeleteObject", s3("files", "/reading/partial/*")), allow("s3:GetObject", [s3("files", "/updates/status.json"), s3("files", "/updates/install.json")]),
      // It files letters, and takes back one that was filed already.
      allow("s3:PutObject", s3("files", "/documents/*")), allow("s3:DeleteObject", [s3("files", "/documents/letters/*"), s3("files", "/documents/attachments/*")]),
      // A person's export and the seals read here. What is past its time is deleted here, and the storage refuses the rest.
      allow("s3:GetObject", s3("files", "/documents/*")), allow(["s3:GetObject", "s3:PutObject", "s3:PutObjectRetention"], s3("kept", "/seals/*")),
      allow(["s3:GetObject", "s3:DeleteObject", "s3:DeleteObjectVersion"], s3("kept", "/documents/signed/*")),
      allow(["s3:GetObject", "s3:PutObject"], s3("files", "/outgoing/*")), allow(["s3:GetObject", "s3:DeleteObject"], s3("files", "/sent/*")),
      // A mark takes a message back that nobody has begun to send.
      allow("s3:PutObject", s3("files", "/sent/*.mark")), ...stops],
    forMany: asATeam,
  });
  // A club sends from any address it has proved. Teams share the one this server has, and its name is the only one it can use.
  fn("Courier", "courier", {
    ...rust("courier", { HARBOR_QUEUE: ref("Outgoing"), HARBOR_MAIL: ref("MailSet"), HARBOR_MAIL_FROM: when("HoldsMany", sender) }), Timeout: 30, MemorySize: 256, DependsOn: "Release",
    statements: [
      inQueue("Outgoing"), allow("sqs:ChangeMessageVisibility", att("Outgoing")), canTellMissing,
      allow(["s3:GetObject", "s3:DeleteObject"], s3("files", "/outgoing/*")), allow("s3:PutObject", [s3("files", "/sent/*"), s3("files", "/jobs/*"), s3("files", "/outgoing/*wake-*.json")]),
      allow("ses:SendEmail", [when("HoldsMany", senderArn, sub(arn("ses", "identity/*"))), arn("ses", `configuration-set/${NAME}`)]),
    ],
  });
  // Reached only with a sign-in to this AWS account that may invoke it. There is no address for it.
  fn("Operator", "operator", {
    ...rust("operator", database("harbor_app")), ...manyOnly, Timeout: 60, MemorySize: 512, networked: true, DependsOn: "Migration",
    statements: [connect("harbor_app"), canTellMissing, ...asATeam],
  });
  fn("Mailer", "mailer", {
    ...python(mailer, { FILES: sub(bucketName("files")), FROM: sender }), ...manyOnly, Timeout: 30, MemorySize: 256,
    statements: [inQueue("Mail"), canTellMissing, allow(["s3:GetObject", "s3:DeleteObject"], s3("files", "/mail/requests/*")), { ...allow("ses:SendEmail", []), Resource: senderArn }],
  });
  fn("Relay", "relay", {
    ...rust("relay", { HARBOR_BUS: ref("Bus") }), Timeout: 60, MemorySize: 256, DependsOn: "Release",
    statements: [inQueue("Events"), canTellMissing, allow("s3:GetObject", s3("files", "/events/*")), allow("events:PutEvents", att("Bus"))],
  });
  // A demo has neither the keys nor the function that calls a provider.
  // Made empty. The keys of the club's own payment providers are put in it by hand, and only this one function reads them.
  add("PaymentKeys", "AWS::SecretsManager::Secret", {
    // A deleted secret keeps its name for a month, so each stack has its own.
    Name: { "Fn::Join": ["-", [sub(`${NAME}-payments`), { "Fn::Select": [0, { "Fn::Split": ["-", { "Fn::Select": [2, { "Fn::Split": ["/", ref("AWS::StackId")] }] }] }] }]] }, Description: "Keys of the payment providers Harbor charges through. The Harbor docs show the shape.", SecretString: "{}", Tags: tags,
  }, { ...clubOnly, DeletionPolicy: "Delete", UpdateReplacePolicy: "Retain" });
  // Somebody may stand at a card reader for some minutes.
  fn("Teller", "payments", {
    ...rust("payments", { HARBOR_PAYMENT_SECRET: ref("PaymentKeys") }), ...clubOnly, Timeout: 240, MemorySize: 256, DependsOn: "Release",
    statements: [
      inQueue("Payments"), canTellMissing, allow("secretsmanager:GetSecretValue", ref("PaymentKeys")), pretends,
      allow(["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], [s3("files", "/payments/asks/*"), s3("files", "/notices/*")]),
      // What it wrote down before it asked, so that a question that comes twice is known as one.
      allow(["s3:GetObject", "s3:PutObject"], s3("files", "/payments/begun/*")), allow("s3:GetObject", s3("files", "/payments/stopped/*")),
      allow(["s3:PutObject", "s3:DeleteObject"], s3("files", "/payments/asking/*")), allow("s3:PutObject", [s3("files", "/payments/answers/*"), s3("files", "/jobs/*")]),
    ],
  });
  fn("Updater", "updater", {
    ...python(updater, {
      NAME: sub(NAME), STACK: ref("AWS::StackId"), VERSION: version, FILES: sub(bucketName("files")), RELEASE: sub(bucketName("release")), DEPLOY_ROLE: when("UpdatesItself", updateRole, ""),
      AUTO: ref("AutoUpdate"), DAY: ref("UpdateDay"), HOUR: ref("UpdateHour"), TIMEZONE: ref("UpdateTimezone"), HOST: withAddress("${Address}"), TARGET: when("PointsItself", att("Edge", "DomainName")), ALERTS: ref("Alerts"),
    }),
    Timeout: 900, MemorySize: 512,
    statements: [
      inQueue("UpdateRequests"),
      allow(["s3:GetObject", "s3:PutObject"], [s3("files", "/updates/*"), s3("release", "/*")]),
      canTellMissing,
      // For the setup guide: does an alarm reach anybody, and are there backups.
      allow("sns:ListSubscriptionsByTopic", arn("sns", `${NAME}-alerts`)),
      allow("rds:DescribeDBClusters", arn("rds", `cluster:${NAME}`)),
    ],
    toUpdate: [
      allow(["cloudformation:DescribeStacks", "cloudformation:DescribeChangeSet", "cloudformation:DeleteChangeSet", "cloudformation:DescribeStackEvents"], ref("AWS::StackId")),
      allow("cloudformation:GetTemplateSummary", "*"),
      allow("sts:AssumeRole", updateRole),
    ],
  });
  const feed = (id, target, from, size, most, rest = {}, more = {}) => add(id, "AWS::Lambda::EventSourceMapping", { FunctionName: ref(target), EventSourceArn: att(from), BatchSize: size, ...more, ...(most ? { ScalingConfig: { MaximumConcurrency: most } } : {}) }, rest);
  feed("WorkerFeed", "Worker", "Jobs", 1, when("HoldsMany", 20, 5));
  feed("RelayFeed", "Relay", "Events", 10, 10);
  feed("CourierFeed", "Courier", "Outgoing", 1, when("HoldsMany", 20, 10), {}, { FunctionResponseTypes: ["ReportBatchItemFailures"] });
  feed("TellerFeed", "Teller", "Payments", 1, 10, clubOnly);
  // One at a time each, because someone is waiting for the answer.
  feed("DirectoryFeed", "Directory", "DirectoryRequests", 1, 10);
  feed("ReaderFeed", "Reader", "ReaderRequests", 1, when("HoldsMany", 10, 2));
  feed("CarrierFeed", "Carrier", "Errands", 1, when("HoldsMany", 100, 30));
  feed("UpdaterFeed", "Updater", "UpdateRequests", 1, 2);
  feed("KeeperFeed", "Keeper", "Hosted", 10, 2, makesDatabases);
  feed("MailerFeed", "Mailer", "Mail", 1, 5, manyOnly);
  const clock = (id, name, target, schedule, { State = "ENABLED", job, input, rest = {} } = {}) => {
    const it = { Id: "it", Arn: att(target), ...(job ? { Input: JSON.stringify({ job }) } : {}), ...(input ? { Input: input } : {}) };
    add(id, "AWS::Events::Rule", { Name: sub(`${NAME}-${name}`), ScheduleExpression: schedule, State, Targets: [it] }, rest);
    add(`${id}Allowed`, "AWS::Lambda::Permission", { FunctionName: ref(target), Action: "lambda:InvokeFunction", Principal: "events.amazonaws.com", SourceArn: att(id) }, rest);
  };
  // A demo has nothing to tidy and calls nobody. Its own clock looks in the bucket first, so it wakes the database only when a copy has ended.
  const State = when("IsDemo", "DISABLED", "ENABLED");
  // Every hour, because midnight comes at another hour for each club, and changes to memberships wait for it.
  clock("Tidy", "tidy", "Worker", "cron(4 * * * ? *)", { State });
  // On a server with many teams nobody can leave a delivery in the bucket, and the hourly clock looks at the rest.
  clock("Follow", "follow", "Worker", "rate(5 minutes)", { State: when("HoldsMany", "DISABLED", State), job: "follow" });
  clock("RoomCheck", "room", "Helper", "rate(1 day)", { input: { "Fn::Sub": ['{"Wanted":"${RequestsAtOnce}","Hosting":"${Hosting}","Demo":"${Demo}","Min":"${DatabaseMin}","Max":"${DatabaseMax}","Cluster":"${Cluster}","Secret":"${Secret}"}', { Cluster: fit.Cluster, Secret: fit.Secret }] } });
  clock("UpdateCheck", "update-check", "Updater", "cron(7 * * * ? *)", { State: when("UpdatesItself", State, "DISABLED") });
  clock("Keep", "keep", "Keeper", when("IsDemo", "rate(15 minutes)", "rate(1 minute)"), { rest: makesDatabases });

  // ------------------------------------------------------------------ sign in
  add("People", "AWS::Cognito::UserPool", {
    UserPoolName: sub(`${NAME}-staff`), UsernameAttributes: ["email"], AutoVerifiedAttributes: ["email"], MfaConfiguration: "ON", EnabledMfas: ["SOFTWARE_TOKEN_MFA"],
    // Passkeys need this plan. It is free for the first 10,000 people a month.
    UserPoolTier: "ESSENTIALS",
    // A passkey checks the person and the device in one go, so it counts as both steps.
    WebAuthnUserVerification: "required", WebAuthnFactorConfiguration: "MULTI_FACTOR_WITH_USER_VERIFICATION",
    AdminCreateUserConfig: {
      AllowAdminCreateUserOnly: true,
      InviteMessageTemplate: { EmailSubject: "Your Harbor sign in", EmailMessage: withAddress("<p>Harbor is ready at <a href=\"https://${Address}\">https://${Address}</a>.</p><p>Sign in as {username} with this first password: {####}</p><p>It works for seven days. You then choose your own password and set up an authenticator app.</p>") },
    },
    Policies: { SignInPolicy: { AllowedFirstAuthFactors: ["PASSWORD", "WEB_AUTHN"] }, PasswordPolicy: { MinimumLength: 12, RequireLowercase: false, RequireUppercase: false, RequireNumbers: false, RequireSymbols: false, TemporaryPasswordValidityDays: 7 } },
    AccountRecoverySetting: { RecoveryMechanisms: [{ Name: "verified_email", Priority: 1 }] }, DeletionProtection: "INACTIVE",
    UserPoolTags: { "harbor:install": sub(NAME) },
  }, { ...oneOnly, DeletionPolicy: "Delete", UpdateReplacePolicy: "Retain" });
  add("SignInDomain", "AWS::Cognito::UserPoolDomain", { UserPoolId: ref("People"), Domain: signInName, ManagedLoginVersion: 2 }, oneOnly);
  add("SignInLook", "AWS::Cognito::ManagedLoginBranding", { UserPoolId: ref("People"), ClientId: ref("SignInClient"), UseCognitoProvidedValues: true }, oneOnly);
  add("SignInClient", "AWS::Cognito::UserPoolClient", {
    UserPoolId: ref("People"), ClientName: "back-office", GenerateSecret: false, SupportedIdentityProviders: ["COGNITO"], PreventUserExistenceErrors: "ENABLED",
    ExplicitAuthFlows: ["ALLOW_USER_AUTH", "ALLOW_USER_SRP_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"], AllowedOAuthFlowsUserPoolClient: true, AllowedOAuthFlows: ["code"], AllowedOAuthScopes: ["openid", "email", "profile"],
    CallbackURLs: [withAddress("https://${Address}/sign-in")], LogoutURLs: [withAddress("https://${Address}/sign-in")],
    IdTokenValidity: 5, AccessTokenValidity: 5, RefreshTokenValidity: 13, TokenValidityUnits: { IdToken: "minutes", AccessToken: "minutes", RefreshToken: "hours" },
  }, oneOnly);
  // Another AdminEmail is another account to AWS, which would delete the one before.
  add("FirstAdmin", "AWS::Cognito::UserPoolUser", {
    UserPoolId: ref("People"), Username: ref("AdminEmail"), DesiredDeliveryMediums: ["EMAIL"],
    UserAttributes: [{ Name: "email", Value: ref("AdminEmail") }, { Name: "email_verified", Value: "true" }],
  }, { DependsOn: ["SignInClient", "SignInLook", "Route"], Condition: "IsForAClub", DeletionPolicy: "Delete", UpdateReplacePolicy: "Retain" });

  // -------------------------------------------------------------------- email
  // With many teams each has its own pool, made by the program, and all of them send from here.
  const sends = { Condition: "SendsFromItsName" };
  add("Sender", "AWS::SES::EmailIdentity", { EmailIdentity: ref("Hostname"), MailFromAttributes: { MailFromDomain: sub("bounce.${Hostname}"), BehaviorOnMxFailure: "USE_DEFAULT_VALUE" } }, sends);
  const line = (id, Name, Type, ResourceRecords) => add(id, "AWS::Route53::RecordSet", { HostedZoneId: ref("HostedZone"), Name, Type, TTL: "3600", ResourceRecords }, sends);
  for (const n of [1, 2, 3]) line(`SenderKey${n}`, att("Sender", `DkimDNSTokenName${n}`), "CNAME", [att("Sender", `DkimDNSTokenValue${n}`)]);
  line("SenderBounces", sub("bounce.${Hostname}"), "MX", [sub("10 feedback-smtp.${AWS::Region}.amazonses.com")]);
  line("SenderSpf", sub("bounce.${Hostname}"), "TXT", ['"v=spf1 include:amazonses.com -all"']);
  line("SenderDmarc", sub("_dmarc.${Hostname}"), "TXT", ['"v=DMARC1; p=quarantine"']);

  // --------------------------------------------------------------------- edge
  add("Gateway", "AWS::ApiGatewayV2::Api", { Name: sub(NAME), ProtocolType: "HTTP", Tags: { "harbor:install": sub(NAME) } });
  add("GatewayLog", "AWS::Logs::LogGroup", { LogGroupName: sub(`/aws/apigateway/${NAME}`), RetentionInDays: 90, Tags: tags }, { DeletionPolicy: "Delete", UpdateReplacePolicy: "Delete" });
  add("GatewayStage", "AWS::ApiGatewayV2::Stage", {
    ApiId: ref("Gateway"), StageName: "$default", AutoDeploy: true, DefaultRouteSettings: { ThrottlingBurstLimit: when("IsDemo", GATEWAY.demo.burst, GATEWAY.usual.burst), ThrottlingRateLimit: when("IsDemo", GATEWAY.demo.rate, GATEWAY.usual.rate), DetailedMetricsEnabled: false },
    AccessLogSettings: { DestinationArn: att("GatewayLog"), Format: '{"at":"$context.requestTime","id":"$context.requestId","method":"$context.httpMethod","status":"$context.status","ms":"$context.responseLatency","error":"$context.integrationErrorMessage"}' },
  });
  add("Integration", "AWS::ApiGatewayV2::Integration", { ApiId: ref("Gateway"), IntegrationType: "AWS_PROXY", IntegrationUri: att("Api"), PayloadFormatVersion: "2.0", TimeoutInMillis: 29500 });
  add("Route", "AWS::ApiGatewayV2::Route", { ApiId: ref("Gateway"), RouteKey: "$default", Target: sub("integrations/${Integration}") });
  add("GatewayAllowed", "AWS::Lambda::Permission", { FunctionName: ref("Api"), Action: "lambda:InvokeFunction", Principal: "apigateway.amazonaws.com", SourceArn: sub(arn("execute-api", "${Gateway}/*")) });

  const seen = (MetricName) => ({ SampledRequestsEnabled: false, CloudWatchMetricsEnabled: true, MetricName });
  // The pages show this sentence as it is.
  const slower = { Block: { CustomResponse: { ResponseCode: 429, CustomResponseBodyKey: "slower", ResponseHeaders: [{ Name: "Retry-After", Value: "120" }] } } };
  const often = (Name, Priority, Limit, by, ScopeDownStatement) => ({ Name, Priority, Action: slower, Statement: { RateBasedStatement: { Limit, ...by, ...(ScopeDownStatement && { ScopeDownStatement }) } }, VisibilityConfig: seen(Name) });
  /** A list that AWS keeps. What is in `counted` is written down and let through. */
  const rule = (Name, Priority, group, counted = []) => ({
    Name, Priority, OverrideAction: { None: {} }, VisibilityConfig: seen(Name),
    Statement: { ManagedRuleGroupStatement: { VendorName: "AWS", Name: group, ...(counted.length && { RuleActionOverrides: counted.map((name) => ({ Name: name, ActionToUse: { Count: {} } })) }) } },
  });
  const address = { AggregateKeyType: "IP" }, asWritten = [{ Priority: 0, Type: "NONE" }];
  const path = (PositionalConstraint, SearchString) => ({ ByteMatchStatement: { FieldToMatch: { UriPath: {} }, PositionalConstraint, SearchString, TextTransformations: asWritten } });
  const pathLike = (RegexString) => ({ RegexMatchStatement: { FieldToMatch: { UriPath: {} }, RegexString, TextTransformations: asWritten } });
  const postTo = (SearchString) => ({ AndStatement: { Statements: [["Method", "POST"], ["UriPath", SearchString]].map(([field, text]) => ({ ByteMatchStatement: { FieldToMatch: { [field]: {} }, PositionalConstraint: "EXACTLY", SearchString: text, TextTransformations: asWritten } })) } });
  // The one place that says what the firewall does, in every region.
  const wall = {
    DefaultAction: { Allow: {} }, VisibilityConfig: seen("all"),
    CustomResponseBodies: { slower: { ContentType: "APPLICATION_JSON", Content: JSON.stringify({ type: "too_many", status: 429, detail: "Too many requests came from your network. Try again in a few minutes." }) } },
    // For the log and everything else AWS shows of a request: no cookie, key, link or question.
    DataProtectionConfig: { DataProtections: [
      { Action: "SUBSTITUTION", Field: { FieldType: "SINGLE_HEADER", FieldKeys: SECRET_HEADERS } }, ...["QUERY_STRING", "BODY"].map((FieldType) => ({ Action: "SUBSTITUTION", Field: { FieldType } })),
    ] },
    Rules: [
      // A company of 250 clubs can come from one address. Why these numbers: docs/spec/07-security.md.
      often("one-address", 0, when("IsDemo", 1000, FROM_ONE_ADDRESS.all), address),
      // Sign in, codes and links. Which session this is, GET /v1/session, is asked by every page and does not count.
      often("signing-in", 1, FROM_ONE_ADDRESS.signIn, address, { OrStatement: { Statements: [pathLike("^/v1/(session/(begin|return)|sign|sign/.*|oauth/.*|method-links/.*|unsubscribe/.*|hosting/(links|codes))$"), postTo("/v1/session"), postTo("/v1/hosting/session")] } }),
      // A waiting page asks every few seconds, so this leaves room for a slow start and not for a script.
      // The member's pages read from under the same path all the time, so only the limit for every address counts those.
      when("IsDemo", often("new-visits", 2, 100, address, { AndStatement: { Statements: [
        path("STARTS_WITH", "/v1/demo"),
        { NotStatement: { Statement: { OrStatement: { Statements: [path("EXACTLY", "/v1/demo/me"), path("STARTS_WITH", "/v1/demo/me/"), path("STARTS_WITH", "/v1/demo/pictures/")] } } } },
      ] } })),
      // One busy team, or an attack on one, does not take the whole server.
      ifMany(often("one-team", 3, FROM_ONE_ADDRESS.all, { AggregateKeyType: "CUSTOM_KEYS", CustomKeys: [{ Header: { Name: "host", TextTransformations: [{ Priority: 0, Type: "LOWERCASE" }] } }] })),
      rule("bad-addresses", 4, "AWSManagedRulesAmazonIpReputationList"),
      rule("bad-inputs", 5, "AWSManagedRulesKnownBadInputsRuleSet"),
      // Bodies hold photos, files and emails written in HTML, a provider's answer to a sign in can be long, and a program may leave out its name.
      rule("common", 6, "AWSManagedRulesCommonRuleSet", ["SizeRestrictions_BODY", "CrossSiteScripting_BODY", "GenericLFI_BODY", "GenericRFI_BODY", "SizeRestrictions_QUERYSTRING", "NoUserAgent_HEADER"]),
      // What staff type into a search can look like SQL, and Harbor hands it to the database apart from the statement.
      rule("sql", 7, "AWSManagedRulesSQLiRuleSet", ["SQLi_QUERYARGUMENTS", "SQLiExtendedPatterns_QUERYARGUMENTS", "SQLi_BODY", "SQLiExtendedPatterns_BODY", "SQLi_COOKIE", "SQLiExtendedPatterns_HEADER"]),
    ],
  };
  add("Wall", "AWS::WAFv2::WebACL", { Name: sub(NAME), Scope: "CLOUDFRONT", ...wall, Tags: tags }, { Condition: "HasFirewall" });
  // AWS keeps this kind only in us-east-1, so for a stack in another region the helper makes it. It keeps no log and no samples there,
  // since both would lie in the United States. As text, because CloudFormation makes a word of every number on its way to a function.
  const away = (...kind) => JSON.stringify(where(wall, ...kind));
  custom("AwayWall", { Kind: "wall", Wall: when("HoldsMany", away("HoldsMany"), when("IsDemo", away("IsDemo"), away())), Tags: tags }, { DependsOn: "HelperRole", Condition: "HasFirewallAway" });
  // AWS takes only a name that starts like this.
  add("WallLog", "AWS::Logs::LogGroup", { LogGroupName: sub(`aws-waf-logs-${NAME}`), RetentionInDays: 90, Tags: tags }, { DeletionPolicy: "Delete", UpdateReplacePolicy: "Delete", Condition: "HasFirewall" });
  // Only what was turned away or would have been.
  add("WallLogs", "AWS::WAFv2::LoggingConfiguration", {
    ResourceArn: att("Wall"), LogDestinationConfigs: [sub(arn("logs", "log-group:${WallLog}"))],
    LoggingFilter: { DefaultBehavior: "DROP", Filters: [{ Behavior: "KEEP", Requirement: "MEETS_ANY", Conditions: ["BLOCK", "COUNT", "EXCLUDED_AS_COUNT"].map((Action) => ({ ActionCondition: { Action } })) }] },
  }, { Condition: "HasFirewall" });
  add("Certificate", "AWS::CertificateManager::Certificate", {
    // The two names are proven by one record.
    DomainName: ref("Hostname"), SubjectAlternativeNames: ifMany([sub("*.${Hostname}")]), ValidationMethod: "DNS", DomainValidationOptions: [{ DomainName: ref("Hostname"), HostedZoneId: ref("HostedZone") }], Tags: tags,
  }, { Condition: "MakesCertificate" });
  for (const [id, Type] of [["Record", "A"], ["RecordV6", "AAAA"]]) {
    add(id, "AWS::Route53::RecordSet", { HostedZoneId: ref("HostedZone"), Name: ref("Hostname"), Type, AliasTarget: { DNSName: att("Edge", "DomainName"), HostedZoneId: CLOUDFRONT_ZONE } }, { Condition: "HasZone" });
    add(id.replace("Record", "TeamsRecord"), "AWS::Route53::RecordSet", { HostedZoneId: ref("HostedZone"), Name: sub("*.${Hostname}"), Type, AliasTarget: { DNSName: att("Edge", "DomainName"), HostedZoneId: CLOUDFRONT_ZONE } }, manyOnly);
  }
  add("SayAddress", "AWS::CloudFront::Function", {
    Name: sub(`${NAME}-address`), AutoPublish: true, FunctionCode: { "Fn::Sub": [SAY_ADDRESS, { EdgeKey: EDGE_KEY }] }, FunctionConfig: { Comment: "Says where a visitor calls from and which address they opened", Runtime: "cloudfront-js-2.0" },
  });
  // The same file for every team, and still kept apart for each address, so that nothing kept for one is ever given to another.
  add("CacheForEach", "AWS::CloudFront::CachePolicy", { CachePolicyConfig: {
    Name: sub(`${NAME}-for-each-address`), MinTTL: 0, DefaultTTL: DAY, MaxTTL: 365 * DAY,
    ParametersInCacheKeyAndForwardedToOrigin: {
      EnableAcceptEncodingGzip: true, EnableAcceptEncodingBrotli: true, HeadersConfig: { HeaderBehavior: "whitelist", Headers: ["x-harbor-host"] },
      CookiesConfig: { CookieBehavior: "none" }, QueryStringsConfig: { QueryStringBehavior: "none" },
    },
  } }, manyOnly);
  const behavior = (cache, rest = {}) => ({ TargetOriginId: "harbor", ViewerProtocolPolicy: "redirect-to-https", Compress: true, CachePolicyId: cache, OriginRequestPolicyId: ALL_VIEWER_EXCEPT_HOST,
    FunctionAssociations: [{ EventType: "viewer-request", FunctionARN: att("SayAddress", "FunctionMetadata.FunctionARN") }], ...rest });
  add("Edge", "AWS::CloudFront::Distribution", {
    Tags: tags,
    DistributionConfig: {
      Enabled: true, Comment: sub(NAME), HttpVersion: "http2and3", IPV6Enabled: true, PriceClass: "PriceClass_All",
      Aliases: when("HasHostname", [ref("Hostname"), ifMany(sub("*.${Hostname}"))]),
      ViewerCertificate: when("HasHostname", { AcmCertificateArn: when("MakesCertificate", ref("Certificate"), ref("DomainCertificateArn")), SslSupportMethod: "sni-only", MinimumProtocolVersion: "TLSv1.2_2021" }),
      WebACLId: when("HasFirewall", att("Wall"), when("HasFirewallAway", att("AwayWall"))),
      Origins: [{
        Id: "harbor", DomainName: sub("${Gateway}.execute-api.${AWS::Region}.${AWS::URLSuffix}"),
        CustomOriginConfig: { OriginProtocolPolicy: "https-only", OriginSSLProtocols: ["TLSv1.2"], OriginReadTimeout: 30 },
        OriginCustomHeaders: [{ HeaderName: "x-harbor-edge", HeaderValue: EDGE_KEY }],
      }],
      DefaultCacheBehavior: behavior(CACHING_DISABLED, { AllowedMethods: ["GET", "HEAD", "OPTIONS", "PUT", "PATCH", "POST", "DELETE"] }),
      CacheBehaviors: [behavior(when("HoldsMany", ref("CacheForEach"), CACHING_OPTIMIZED), { PathPattern: "/assets/*", AllowedMethods: ["GET", "HEAD"] })],
    },
  });

  // ------------------------------------------------------------------- alarms
  alarms(add, out);
  dashboard(add, out);
  // What the program writes down as an alarm. For one organization it hands the number over itself (watch.rs).
  const counted = (id, log, MetricName, FilterPattern) => add(id, "AWS::Logs::MetricFilter", {
    LogGroupName: ref(log), FilterPattern, MetricTransformations: [{ MetricNamespace: sub(NAME), MetricName, MetricValue: "1" }],
  }, manyOnly);
  for (const id of ["Api", "Worker", "Keeper", "Directory", "Migrate"]) counted(`${id}Alarms`, `${id}Log`, "alarms", '{ ($.fields.alarm = "*") && ($.fields.alarm != "billing_work") }');
  counted("BillingAlarms", "WorkerLog", "billing_work", '{ $.fields.alarm = "billing_work" }');

  Object.assign(out, access());
  waitFor(out, "Enough");

  return {
    AWSTemplateFormatVersion: "2010-09-09",
    Description: `Harbor ${version}: open source club management, all in this account. https://github.com/CoderHelm/harbor`,
    Metadata: metadata, Parameters: parameters, Rules: rules, Conditions: conditions, Resources: out,
    Outputs: {
      Address: { Description: "Open Harbor here.", Value: withAddress("https://${Address}") },
      HostnameTarget: { Condition: "PointsItself", Description: "Point your host name here with a CNAME record.", Value: att("Edge", "DomainName") },
      Version: { Value: version },
      EventBus: { Description: "Every change is an event here.", Value: ref("Bus") },
      FailingAlarm: { Value: att("Failing") },
      Dashboard: { Condition: "RunsByTheClock", Description: "How Harbor is doing, on one page.", Value: sub("https://${AWS::Region}.console.aws.amazon.com/cloudwatch/home?region=${AWS::Region}#dashboards/dashboard/" + NAME) },
      Room: { Description: "How much Harbor does at once, and whether the database needs a restart for a new DatabaseMax.", Value: att("Room", "Says") },
    },
  };
}
