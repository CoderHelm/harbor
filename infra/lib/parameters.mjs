import { ref } from "./names.mjs";

/** What a person fills in. Only the email is needed. */
export const parameters = {
  AdminEmail: {
    Type: "String", MaxLength: 128, AllowedPattern: "^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$", ConstraintDescription: "an email address",
    Description: "You become the first admin. AWS emails you a first password when the stack is complete. Alarms go here too. You can change it later: alarms then go to the new address, and the first sign-in stays.",
  },
  Stage: {
    Type: "String", Default: "prod", AllowedPattern: "^[a-z][a-z0-9]{0,14}$", ConstraintDescription: "up to 15 lower case letters and digits, starting with a letter",
    Description: "A short name for this install. Everything it makes is named harbor-<name>-. Name the stack harbor-<name> too. It cannot be changed later.",
  },
  Hostname: {
    Type: "String", Default: "", AllowedPattern: "^$|^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\\.)+[a-z]{2,63}$",
    Description: "Your own address, such as harbor.example.com. Empty for a free CloudFront address. Needs the zone or the certificate below.",
  },
  HostedZone: {
    Type: "String", Default: "", AllowedPattern: "^$|^Z[A-Z0-9]{1,31}$", ConstraintDescription: "the id of a hosted zone, such as Z followed by letters and digits",
    Description: "The id of the public Route 53 zone in this account that Hostname is in. Harbor then makes the certificate and the records itself. Works only for installs in us-east-1.",
  },
  DomainCertificateArn: {
    Type: "String", Default: "", AllowedPattern: "^$|^arn:aws[a-z-]*:acm:us-east-1:[0-9]{12}:certificate/[0-9a-f-]+$",
    Description: "Your own certificate for Hostname, from AWS Certificate Manager in us-east-1. Empty when HostedZone is filled in.",
  },
  DatabaseMin: {
    Type: "String", Default: "0.5", AllowedValues: ["0", "0.5", "1", "2", "4", "8"],
    Description: "The least the database runs at. From 0.5 it is always awake. 0 is for a public demo, whose database sleeps after 10 minutes without use. In an install for a club the regular work keeps the database awake, so 0 saves nothing.",
  },
  DatabaseMax: {
    Type: "Number", Default: 8, MinValue: 1, MaxValue: 128,
    Description: "The most the database grows to when it is busy.",
  },
  RequestsAtOnce: {
    Type: "String", Default: "auto", AllowedPattern: "^(auto|0|[1-9][0-9]{0,2}|1000)$", ConstraintDescription: "auto, or a number up to 1000",
    Description: "The most requests answered at the same moment. auto fits it to the database and to what the account has free. A number is taken as it is, as far as the account has it. 0 is no limit, or 60 with many teams.",
  },
  Standby: {
    Type: "String", Default: "off", AllowedValues: ["off", "on"],
    Description: "on keeps a second database copy in another zone, ready to take over. It costs as much again.",
  },
  Firewall: {
    Type: "String", Default: "on", AllowedValues: ["off", "on"],
    Description: "on puts AWS WAF in front: a limit on requests from one address, and lists of known attacks.",
  },
  RestoreFromSnapshot: {
    Type: "String", Default: "", MaxLength: 300,
    Description: "Start from a database snapshot, such as the one kept when an install was deleted. Choose it when you install. It cannot be changed later, because that would replace the database.",
  },
  KeepFilesOnDelete: {
    Type: "String", Default: "true", AllowedValues: ["true", "false"],
    Description: "Whether deleting the stack keeps the bucket of files. The bucket of signed papers and a last snapshot of the database are always kept.",
  },
  AutoUpdate: {
    Type: "String", Default: "off", AllowedValues: ["off", "on"],
    Description: "off: an admin presses Update in Harbor. on: Harbor also updates itself in the hour below.",
  },
  ReaderAddress: {
    Type: "String", Default: "off", AllowedValues: ["off", "on"],
    Description: "on gives Harbor one address that never changes when it reads your current system's database, for a firewall that lets in known addresses only. About 37 dollars a month. Leave this alone: Harbor turns it on and off itself.",
  },
  AccountInNames: {
    Type: "String", Default: "on", AllowedValues: ["on", "off"],
    Description: "off leaves your AWS account number out of the addresses people see. Choose it when you install. It cannot be changed later, because that would replace the bucket of files.",
  },
  Hosting: {
    Type: "String", Default: "one", AllowedValues: ["one", "many"],
    Description: "one: this Harbor is for one organization and its clubs. many: it holds many teams, each with its own address under Hostname, its own staff and its own database. Choose it when you install. It cannot be changed later.",
  },
  MailFrom: {
    Type: "String", Default: "", AllowedPattern: "^$|^[^\\s@<>\"]+@[a-z0-9.-]+\\.[a-z]{2,63}$", ConstraintDescription: "an email address, or empty",
    Description: "With many teams: who invitations and links come from. Empty for no-reply@ your Hostname, which is then set up for email with DKIM, SPF and DMARC. For another address, its domain has to be verified in Amazon SES in this account and region.",
  },
  SignUp: {
    Type: "String", Default: "off", AllowedValues: ["off", "on"],
    Description: "With many teams: on lets anybody make a team at /start under your Hostname. off lets only people make one whom you invited with the teams command.",
  },
  Terms: {
    Type: "String", Default: "", MaxLength: 300, AllowedPattern: "^$|^https://[^\\s\"<>]+$", ConstraintDescription: "an address that starts with https://",
    Description: "With many teams: the page with the terms that whoever makes a team agrees to. Needed for SignUp.",
  },
  Demo: {
    Type: "String", Default: "off", AllowedValues: ["off", "on"],
    Description: "on makes this a public demo that anyone can enter without a login, with invented members and nothing kept. Never for a club: Harbor refuses it when the database holds a real one.",
  },
  RolesBoundary: {
    Type: "String", Default: "", AllowedPattern: "^$|^arn:aws[a-z-]*:iam::[0-9]{12}:policy/[A-Za-z0-9+=,.@_/-]+$",
    Description: "Leave empty. For people who deploy Harbor with their own pipeline: a policy that limits every role in this stack. Harbor then has no role to update itself with, and the pipeline does it.",
  },
  UpdateDay: { Type: "String", Default: "sun", AllowedValues: ["daily", "mon", "tue", "wed", "thu", "fri", "sat", "sun"], Description: "The day for automatic updates." },
  UpdateHour: { Type: "Number", Default: 3, MinValue: 0, MaxValue: 23, Description: "The hour for automatic updates, in the time zone below." },
  UpdateTimezone: { Type: "String", Default: "UTC", AllowedPattern: "^(UTC|[A-Za-z_]+(/[A-Za-z0-9_+-]+)+)$", Description: "Such as America/New_York." },
};

const groups = [
  ["You", ["AdminEmail", "Stage"]],
  ["Address", ["Hostname", "HostedZone", "DomainCertificateArn", "AccountInNames", "Firewall"]],
  ["Database", ["DatabaseMin", "DatabaseMax", "RequestsAtOnce", "Standby", "RestoreFromSnapshot"]],
  ["Updates", ["AutoUpdate", "UpdateDay", "UpdateHour", "UpdateTimezone", "RolesBoundary"]],
  ["Reading your current system", ["ReaderAddress"]],
  ["Deleting", ["KeepFilesOnDelete"]],
  ["Many teams", ["Hosting", "MailFrom", "SignUp", "Terms"]],
  ["Public demo", ["Demo"]],
];

export const metadata = {
  "AWS::CloudFormation::Interface": { ParameterGroups: groups.map(([label, names]) => ({ Label: { default: label }, Parameters: names })) },
};

const is = (name, value) => ({ "Fn::Equals": [{ Ref: name }, value] });
const not = (condition) => ({ "Fn::Not": [condition] });
export const conditions = {
  HasHostname: { "Fn::And": [not(is("Hostname", "")), { "Fn::Or": [not(is("DomainCertificateArn", "")), not(is("HostedZone", ""))] }] },
  HasZone: { "Fn::And": [not(is("Hostname", "")), not(is("HostedZone", ""))] },
  MakesCertificate: { "Fn::And": [{ Condition: "HasZone" }, is("DomainCertificateArn", "")] },
  PointsItself: { "Fn::And": [{ Condition: "HasHostname" }, is("HostedZone", "")] },
  AccountInNames: is("AccountInNames", "on"),
  IsDemo: is("Demo", "on"),
  HasReaderAddress: is("ReaderAddress", "on"),
  RunsByTheClock: is("Demo", "off"),
  UpdatesItself: is("RolesBoundary", ""),
  HoldsMany: is("Hosting", "many"),
  HoldsOne: is("Hosting", "one"),
  IsForAClub: { "Fn::And": [is("Demo", "off"), is("Hosting", "one")] },
  MakesDatabases: { "Fn::Or": [is("Demo", "on"), is("Hosting", "many")] },
  SendsFromItsName: { "Fn::And": [is("Hosting", "many"), is("MailFrom", "")] },
  Sleeps: is("DatabaseMin", "0"),
  LimitsRequests: { "Fn::And": [is("Hosting", "many"), not(is("RequestsAtOnce", "auto")), not(is("RequestsAtOnce", "0"))] },
  HasStandby: is("Standby", "on"),
  AwayFromEdge: { "Fn::Not": [is("AWS::Region", "us-east-1")] },
  HasFirewall: { "Fn::And": [is("Firewall", "on"), is("AWS::Region", "us-east-1")] },
  HasFirewallAway: { "Fn::And": [is("Firewall", "on"), not(is("AWS::Region", "us-east-1"))] },
  FromSnapshot: not(is("RestoreFromSnapshot", "")),
};

export const rules = {
  ManyTeamsNeed: {
    RuleCondition: is("Hosting", "many"),
    Assertions: [
      { Assert: { "Fn::And": [not(is("Hostname", "")), not(is("HostedZone", ""))] }, AssertDescription: "Hosting many teams needs Hostname and HostedZone, because each team gets its own address under it." },
      { Assert: not(is("DatabaseMin", "0")), AssertDescription: "A server with many teams is never asleep. Choose a DatabaseMin of 0.5 or more." },
      { Assert: not({ "Fn::Contains": [["1", "2", "3", "4", "5", "6", "7"], ref("DatabaseMax")] }), AssertDescription: "Each team has connections of its own, and a smaller database does not allow enough of them. Choose a DatabaseMax of 8 or more." },
      { Assert: is("Demo", "off"), AssertDescription: "A public demo cannot hold teams. Install it on its own." },
      { Assert: is("KeepFilesOnDelete", "true"), AssertDescription: "The files of teams are kept when the stack is deleted." },
    ],
  },
  SignUpNeeds: {
    RuleCondition: is("SignUp", "on"),
    Assertions: [
      { Assert: is("Hosting", "many"), AssertDescription: "Only a Harbor with many teams has a sign up." },
      { Assert: not(is("Terms", "")), AssertDescription: "SignUp needs Terms, the page that whoever signs up agrees to." },
    ],
  },
  HostedZoneNeedsRegion: {
    RuleCondition: not(is("HostedZone", "")),
    Assertions: [{ Assert: is("AWS::Region", "us-east-1"), AssertDescription: "HostedZone works only in us-east-1. Change the region at the top right, or make a certificate there and fill in DomainCertificateArn instead." }],
  },
  HostnameNeedsItsCertificate: {
    Assertions: [{
      Assert: { "Fn::Or": [
        { "Fn::And": [is("Hostname", ""), is("HostedZone", ""), is("DomainCertificateArn", "")] },
        { "Fn::And": [not(is("Hostname", "")), { "Fn::Or": [not(is("HostedZone", "")), not(is("DomainCertificateArn", ""))] }] },
      ] },
      AssertDescription: "Fill in Hostname together with HostedZone or DomainCertificateArn, or none of the three.",
    }],
  },
};
