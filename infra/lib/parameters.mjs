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
    Description: "Your own address, such as harbor.example.com. Empty for a free CloudFront address. Needs the certificate below.",
  },
  DomainCertificateArn: {
    Type: "String", Default: "", AllowedPattern: "^$|^arn:aws[a-z-]*:acm:us-east-1:[0-9]{12}:certificate/[0-9a-f-]+$",
    Description: "The certificate for Hostname, from AWS Certificate Manager in us-east-1. Empty when Hostname is empty.",
  },
  DatabaseMin: {
    Type: "String", Default: "0", AllowedValues: ["0", "0.5", "1", "2", "4", "8"],
    Description: "The least the database runs at. 0 lets it sleep when nobody uses Harbor, and the first page after that takes about 15 seconds. Use 0.5 or more for a club that is open.",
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
  UpdateDay: { Type: "String", Default: "sun", AllowedValues: ["daily", "mon", "tue", "wed", "thu", "fri", "sat", "sun"], Description: "The day for automatic updates." },
  UpdateHour: { Type: "Number", Default: 3, MinValue: 0, MaxValue: 23, Description: "The hour for automatic updates, in the time zone below." },
  UpdateTimezone: { Type: "String", Default: "UTC", AllowedPattern: "^(UTC|[A-Za-z_]+(/[A-Za-z0-9_+-]+)+)$", Description: "Such as America/New_York." },
};

const groups = [
  ["You", ["AdminEmail", "Stage"]],
  ["Address", ["Hostname", "DomainCertificateArn", "Firewall"]],
  ["Database", ["DatabaseMin", "DatabaseMax", "Standby", "RestoreFromSnapshot"]],
  ["Updates", ["AutoUpdate", "UpdateDay", "UpdateHour", "UpdateTimezone"]],
  ["Deleting", ["KeepFilesOnDelete"]],
];

export const metadata = {
  "AWS::CloudFormation::Interface": { ParameterGroups: groups.map(([label, names]) => ({ Label: { default: label }, Parameters: names })) },
};

const is = (name, value) => ({ "Fn::Equals": [{ Ref: name }, value] });
const not = (condition) => ({ "Fn::Not": [condition] });
export const conditions = {
  HasHostname: { "Fn::And": [not(is("Hostname", "")), not(is("DomainCertificateArn", ""))] },
  Sleeps: is("DatabaseMin", "0"),
  HasStandby: is("Standby", "on"),
  HasFirewall: { "Fn::And": [is("Firewall", "on"), is("AWS::Region", "us-east-1")] },
  FromSnapshot: not(is("RestoreFromSnapshot", "")),
};

export const rules = {
  HostnameNeedsItsCertificate: {
    Assertions: [{
      Assert: { "Fn::Or": [{ "Fn::And": [is("Hostname", ""), is("DomainCertificateArn", "")] }, { "Fn::And": [not(is("Hostname", "")), not(is("DomainCertificateArn", ""))] }] },
      AssertDescription: "Fill in both Hostname and DomainCertificateArn, or neither.",
    }],
  },
};
