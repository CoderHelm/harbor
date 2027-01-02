/**
 * What each of Harbor's functions may do with files on AWS, read from the template that a release is built with:
 *   node crates/harbor-proof/rights.mjs [folder of Harbor]
 * src/rights_on_aws.rs answers by it. Nothing here is written by hand, so a right that is missing in the template is missing in the stories.
 */
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const root = resolve(process.argv[2] ?? ".");
const from = (file) => import(pathToFileURL(`${root}/infra/${file}`));
const { build } = await from("build.mjs");
const { where } = await from("lib/where.mjs");

// A club that installs Harbor for itself.
const t = where(build({ version: "v1.0.0", program: "0".repeat(64) }).Resources, "HoldsOne", "IsForAClub");
const list = (v) => [v].flat();
const filled = (v) => (v?.["Fn::Sub"] ? list(v["Fn::Sub"])[0] : v);

/** Only what is about files, with `files/jobs/*` for a place in the bucket and `files` for the bucket itself. */
function aboutFiles(statements) {
  const out = [];
  for (const s of statements) {
    if (s.NotAction || s.NotResource) throw new Error(`rights.mjs cannot read ${JSON.stringify(s)}`);
    const actions = list(s.Action).filter((a) => a === "*" || a.startsWith("s3:"));
    if (actions.length === 0) continue;
    // The stand-in is asked without a certificate, and a real bucket never is.
    if (s.Effect === "Deny" && JSON.stringify(s.Condition) === '{"Bool":{"aws:SecureTransport":"false"}}') continue;
    if (s.Condition) throw new Error(`rights.mjs cannot read the condition of ${JSON.stringify(s)}`);
    const places = list(s.Resource).map(filled).map((r) => {
      if (r === "*") return r;
      const named = typeof r === "string" && r.match(/^arn:\$\{AWS::Partition\}:s3:::harbor-\$\{Stage\}-([a-z]+)-\$\{Own\}(\/.*)?$/);
      if (!named) throw new Error(`rights.mjs cannot read the place ${JSON.stringify(r)}`);
      return named[1] + (named[2] ?? "");
    });
    out.push({ allow: s.Effect === "Allow", actions, places });
  }
  return out;
}

const all = (type) => Object.values(t).filter((r) => r.Type === type).map((r) => r.Properties);
const of = (name) => aboutFiles(t[name].Properties.PolicyDocument.Statement);
const refusals = all("AWS::S3::BucketPolicy").flatMap((p) => aboutFiles(p.PolicyDocument.Statement));
const doors = all("AWS::EC2::VPCEndpoint").filter((p) => p.VpcId.Ref === "Network" && JSON.stringify(p.ServiceName).includes(".s3"));
if (doors.length !== 1) throw new Error(`the network has ${doors.length} ways to the files`);

const out = {};
for (const f of all("AWS::Lambda::Function")) {
  const role = f.Environment?.Variables?.HARBOR_ROLE;
  if (!role) continue;
  const own = t[f.Role["Fn::GetAtt"][0]].Properties;
  // Each of these has to allow it, and a refusal anywhere wins.
  const each = [(own.Policies ?? []).flatMap((p) => aboutFiles(p.PolicyDocument.Statement)), of("Boundary")];
  if (f.VpcConfig) each.push(aboutFiles(doors[0].PolicyDocument.Statement));
  out[role] = { each, refusals };
}
console.log(JSON.stringify(out));
