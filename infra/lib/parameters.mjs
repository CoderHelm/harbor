/** What a person fills in. Only the email is needed. */
export const parameters = {
  AdminEmail: {
    Type: "String", MaxLength: 128, AllowedPattern: "^[^\\s@]+@[^\\s@]+\\.[^\\s@]+$", ConstraintDescription: "an email address",
    Description: "You become the first admin. AWS emails you a first password when the stack is complete. Alarms go here too.",
  },
  Stage: {
    Type: "String", Default: "prod", AllowedPattern: "^[a-z][a-z0-9]{0,14}$", ConstraintDescription: "up to 15 lower case letters and digits, starting with a letter",
    Description: "A short name for this install. Everything it makes is named harbor-<name>-. Name the stack harbor-<name> too.",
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
    Description: "The least the database runs at. From 0.5 it is always awake. 0 is only for trying Harbor out: the database sleeps after 30 minutes without use, and then the first person, also one at the door, waits 15 seconds or more.",
  },
  DatabaseMax: {
    Type: "Number", Default: 8, MinValue: 1, MaxValue: 128,
    Description: "The most the database grows to when it is busy.",
  },
  Standby: {
    Type: "String", Default: "off", AllowedValues: ["off", "on"],
    Description: "on keeps a second database copy in another zone, ready to take over. It costs as much again.",
  },
  Firewall: {
    Type: "String", Default: "on", AllowedValues: ["off", "on"],
    Description: "on puts AWS WAF in front, with a limit on requests from one address. Works only for installs in us-east-1.",
  },
  RestoreFromSnapshot: {
    Type: "String", Default: "", MaxLength: 300,
    Description: "Start from a database snapshot, such as the one kept when an install was deleted. Never change it on a running install: that replaces the database.",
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
  ["Address", ["Hostname", "HostedZone", "DomainCertificateArn", "Firewall"]],
  ["Database", ["DatabaseMin", "DatabaseMax", "Standby", "RestoreFromSnapshot"]],
  ["Updates", ["AutoUpdate", "UpdateDay", "UpdateHour", "UpdateTimezone", "RolesBoundary"]],
  ["Reading your current system", ["ReaderAddress"]],
  ["Deleting", ["KeepFilesOnDelete"]],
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
  IsDemo: is("Demo", "on"),
  HasReaderAddress: is("ReaderAddress", "on"),
  UpdatesItself: is("RolesBoundary", ""),
  IsForAClub: is("Demo", "off"),
  Sleeps: is("DatabaseMin", "0"),
  HasStandby: is("Standby", "on"),
  HasFirewall: { "Fn::And": [is("Firewall", "on"), is("AWS::Region", "us-east-1")] },
  FromSnapshot: not(is("RestoreFromSnapshot", "")),
};

export const rules = {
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
