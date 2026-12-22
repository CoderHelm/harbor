/** The names of one install. Everything it owns starts with `harbor-<stage>-`. */
export const sub = (text) => ({ "Fn::Sub": text });
export const ref = (name) => ({ Ref: name });
export const att = (name, attribute = "Arn") => ({ "Fn::GetAtt": [name, attribute] });
export const when = (condition, yes, no = { Ref: "AWS::NoValue" }) => ({ "Fn::If": [condition, yes, no] });

export const NAME = "harbor-${Stage}";
export const bucketName = (kind) => `${NAME}-${kind}-\${AWS::AccountId}-\${AWS::Region}`;
export const arn = (service, rest) => `arn:\${AWS::Partition}:${service}:\${AWS::Region}:\${AWS::AccountId}:${rest}`;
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
