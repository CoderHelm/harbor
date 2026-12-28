/** The names of one install. Everything it owns starts with `harbor-<stage>-`. */
// The first part of the stack's own id, different for every install.
const INSTALL = { "Fn::Select": [0, { "Fn::Split": ["-", { "Fn::Select": [2, { "Fn::Split": ["/", { Ref: "AWS::StackId" }] }] }] }] };
// Installs made before there was a choice have the account's number in these names, and keep it.
const OWN = { "Fn::If": ["AccountInNames", { "Fn::Join": ["-", [{ Ref: "AWS::AccountId" }, INSTALL]] }, INSTALL] };
export const signInName = { "Fn::If": ["AccountInNames", { "Fn::Sub": "harbor-${Stage}-${AWS::AccountId}" }, { "Fn::Sub": ["harbor-${Stage}-${Install}", { Install: INSTALL }] }] };
export const sub = (text) => ({ "Fn::Sub": text.includes("${Own}") ? [text, { Own: OWN }] : text });
export const ref = (name) => ({ Ref: name });
export const att = (name, attribute = "Arn") => ({ "Fn::GetAtt": [name, attribute] });
export const when = (condition, yes, no = { Ref: "AWS::NoValue" }) => ({ "Fn::If": [condition, yes, no] });

export const NAME = "harbor-${Stage}";
// A bucket can outlive its stack, so its name is never used twice.
export const bucketName = (kind) => `${NAME}-${kind}-\${Own}`;
export const arn = (service, rest) => `arn:\${AWS::Partition}:${service}:\${AWS::Region}:\${AWS::AccountId}:${rest}`;
/** AWS keeps the firewall in front of CloudFront, and that firewall's log, in this one region whatever region an install is in. */
export const atEdge = (service, rest) => arn(service, rest).replace("${AWS::Region}", "us-east-1");
export const s3 = (kind, rest = "") => `arn:\${AWS::Partition}:s3:::${bucketName(kind)}${rest}`;
export const iam = (rest) => `arn:\${AWS::Partition}:iam::\${AWS::AccountId}:${rest}`;

export const allow = (actions, resources, extra = {}) => ({
  Effect: "Allow",
  Action: actions,
  Resource: [resources].flat().map((r) => (typeof r === "string" && r.includes("${") ? sub(r) : r)),
  ...extra,
});
export const policy = (...statements) => ({ Version: "2012-10-17", Statement: statements });
export const assumedBy = (service) => policy({ Effect: "Allow", Principal: { Service: service }, Action: "sts:AssumeRole" });
export const tags = [{ Key: "harbor:install", Value: sub(NAME) }];
