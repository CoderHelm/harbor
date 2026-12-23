/**
 * Where CloudFormation fetches a release's template from. It only takes one from S3.
 *
 *   v1.2.3/harbor.json    written once and never changed, with what proves it beside it
 *   latest.json           the one key that is written again, with each release
 *
 * infra/releases/template.yaml is written from here:  node infra/releases/build.mjs
 */
export const BUCKET = "harborforclubs-releases";
export const REGION = "us-east-1";
export const ADDRESS = `https://${BUCKET}.s3.${REGION}.amazonaws.com`;
/** What a release puts there. The program itself stays with the release on GitHub, and the template holds its hash. */
export const FILES = ["harbor.json", "SHA256SUMS", "SHA256SUMS.sigstore.json"];
export const VERSION = /^v\d+\.\d+\.\d+$/;
const SITE = "https://harborforclubs.com";

const bucket = (rest = "") => ({ "Fn::Sub": `arn:\${AWS::Partition}:s3:::${BUCKET}${rest}` });
const deny = (Sid, Action, Resource, Condition) => ({ Sid, Effect: "Deny", Principal: "*", Action, Resource, ...(Condition && { Condition }) });

/** What GitHub's role may do: add a release, and point to it. Everything else is an administrator's. */
export const publisher = {
  Version: "2012-10-17",
  Statement: [{ Effect: "Allow", Action: ["s3:PutObject", "s3:GetObject"], Resource: [bucket("/v*/*"), bucket("/latest.json")] }],
};

export const releases = () => ({
  AWSTemplateFormatVersion: "2010-09-09",
  Description: "Where CloudFormation fetches the template of a Harbor release. An administrator applies this. Written by infra/releases/build.mjs.",
  Rules: { Region: { Assertions: [{ Assert: { "Fn::Equals": [{ Ref: "AWS::Region" }, REGION] }, AssertDescription: `The address of the templates names ${REGION}, so this stack lives there.` }] } },
  Resources: {
    Bucket: {
      Type: "AWS::S3::Bucket", DeletionPolicy: "RetainExceptOnCreate", UpdateReplacePolicy: "Retain",
      Properties: {
        BucketName: BUCKET,
        BucketEncryption: { ServerSideEncryptionConfiguration: [{ ServerSideEncryptionByDefault: { SSEAlgorithm: "AES256" } }] },
        OwnershipControls: { Rules: [{ ObjectOwnership: "BucketOwnerEnforced" }] },
        // Anybody may read, by the policy below and in no other way.
        PublicAccessBlockConfiguration: { BlockPublicAcls: true, IgnorePublicAcls: true, BlockPublicPolicy: false, RestrictPublicBuckets: false },
        VersioningConfiguration: { Status: "Enabled" },
        CorsConfiguration: { CorsRules: [{ AllowedMethods: ["GET"], AllowedOrigins: [SITE], MaxAge: 3600 }] },
        Tags: [{ Key: "Name", Value: BUCKET }],
      },
    },
    BucketPolicy: {
      Type: "AWS::S3::BucketPolicy", DeletionPolicy: "RetainExceptOnCreate", UpdateReplacePolicy: "Retain",
      Properties: {
        Bucket: { Ref: "Bucket" },
        PolicyDocument: {
          Version: "2012-10-17",
          Statement: [
            // Files, and no list of them.
            { Sid: "AnybodyReads", Effect: "Allow", Principal: "*", Action: "s3:GetObject", Resource: bucket("/*") },
            deny("OnlyEncrypted", "s3:*", [bucket(), bucket("/*")], { Bool: { "aws:SecureTransport": "false" } }),
            // A write without the header could replace a file. With it, S3 refuses when the file is there.
            deny("AReleaseIsWrittenOnce", "s3:PutObject", bucket("/v*/*"), { Null: { "s3:if-none-match": "true" } }),
            deny("AReleaseStays", ["s3:DeleteObject", "s3:DeleteObjectVersion"], bucket("/v*/*")),
          ],
        },
      },
    },
  },
  Outputs: { Address: { Value: ADDRESS } },
});
