import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { build } from "../../infra/build.mjs";
import { ADDRESS, BUCKET, REGION } from "../../infra/lib/releases.mjs";
import { costs, launchLink, newest, parameters, PRICE, UNITS, wrong } from "../client/install.js";
import { install, REGIONS } from "../pages/install.mjs";

const page = install({ asset: (n) => `/assets/${n}`, code: (text) => `<pre><code>${text}</code></pre>` });
const template = build({ version: "v1.2.3", program: "a".repeat(64) }).Parameters;
const usual = { region: "us-east-1", address: "aws", host: "", zone: "", certificate: "", size: "0.5", standby: "off", updates: "off", day: "sun", hour: "3", timezone: "UTC", stage: "prod" };
const zone = { ...usual, address: "zone", host: "harbor.example.com", zone: "Z0EXAMPLE" };
const certificate = { ...usual, address: "certificate", host: "harbor.example.com", certificate: "arn:aws:acm:us-east-1:123456789012:certificate/0a1b2c3d-0000" };
const given = (link) => new Map([...new URLSearchParams(link.split("?").at(-1))]);
/** What CloudFormation would refuse. */
const refused = (values) => Object.entries(values).filter(([name, value]) => {
  const p = template[name];
  return !p || (p.AllowedValues && !p.AllowedValues.includes(value)) || (p.AllowedPattern && !new RegExp(p.AllowedPattern).test(value))
    || (p.MaxLength && value.length > p.MaxLength) || (p.Type === "Number" && !(Number(value) >= p.MinValue && Number(value) <= p.MaxValue));
}).map(([name]) => name);

test("the link names only parameters the template has, with values it takes, and the email is all that is left to type", () => {
  for (const a of [usual, zone, certificate, { ...usual, region: "eu-west-1", standby: "on", updates: "on", hour: "23", timezone: "America/New_York" }]) {
    assert.deepEqual(wrong(a), {});
    const link = launchLink(a, ADDRESS, "v1.2.3"), found = given(link), names = [...found.keys()].filter((k) => k.startsWith("param_")).map((k) => k.slice(6));
    assert.deepEqual(names, Object.keys(parameters(a)));
    assert.deepEqual(refused(Object.fromEntries(names.map((n) => [n, found.get(`param_${n}`)]))), []);
    const typed = Object.entries(template).filter(([n, p]) => p.Default === undefined && !names.includes(n)).map(([n]) => n);
    assert.deepEqual(typed, ["AdminEmail"], "A parameter without a default has to be asked on the page.");
  }
});

test("a parameter that is renamed is found", () => {
  assert.deepEqual(refused({ ...parameters(usual), Standbye: "on" }), ["Standbye"]);
  assert.deepEqual(refused({ ...parameters(usual), Standby: "yes" }), ["Standby"]);
});

test("the link is the one AWS documents, for the region and the version that were chosen", () => {
  const link = launchLink({ ...zone, stage: "club" }, ADDRESS, "v1.2.3");
  assert.ok(link.startsWith("https://us-east-1.console.aws.amazon.com/cloudformation/home?region=us-east-1#/stacks/create/review?templateURL=https%3A%2F%2F"), link);
  assert.equal(given(link).get("templateURL"), `https://${BUCKET}.s3.${REGION}.amazonaws.com/v1.2.3/harbor.json`);
  assert.equal(given(link).get("stackName"), "harbor-club");
  assert.equal(given(link).get("param_AccountInNames"), "off");
  // The template is in one region, and a stack in any other can use it.
  assert.equal(given(launchLink({ ...usual, region: "eu-west-1" }, ADDRESS, "v1.2.3")).get("templateURL"), given(link).get("templateURL"));
});

test("an answer that would stop the install is refused before AWS sees it", () => {
  assert.deepEqual(Object.keys(wrong({ ...zone, region: "eu-west-1" })), ["zone"]);
  assert.deepEqual(Object.keys(wrong({ ...zone, zone: "harbor.example.com" })), ["zone"]);
  assert.deepEqual(Object.keys(wrong({ ...zone, host: "https://harbor.example.com/" })), ["host"]);
  assert.deepEqual(Object.keys(wrong({ ...certificate, certificate: certificate.certificate.replace("us-east-1", "eu-west-1") })), ["certificate"]);
  assert.deepEqual(Object.keys(wrong({ ...usual, stage: "Prod 1" })), ["stage"]);
  assert.equal(parameters({ ...usual, region: "eu-west-1" }).Firewall, "on");
  // What was typed for another answer does not go along.
  assert.deepEqual([parameters({ ...zone, address: "aws" }).Hostname, parameters({ ...zone, address: "certificate" }).HostedZone], ["", ""]);
});

test("the cost is the one the docs work out", () => {
  const docs = readFileSync(new URL("../../docs/costs.md", import.meta.url), "utf8");
  for (const said of [`$${PRICE.unit} an hour`, `${PRICE.hours} hours = **$43.80**`, "**$87.60**", "so $11.", "so $7.30.", "so $0.80", "so $4.10", "about **$60 a month**", "about **$56** from February 2027"]) assert.ok(docs.includes(said), said);
  const before = Date.UTC(2026, 11, 28), after = Date.UTC(2027, 1, 1);
  assert.equal(costs(usual, before).total.toFixed(2), "59.70");
  assert.equal(costs(usual, after).total.toFixed(2), "56.00");
  assert.ok(page.includes('<span id="total">$59.70</span>'), "what is shown without a script");
  assert.equal(costs({ ...usual, size: "1", standby: "on" }, before).total.toFixed(2), "191.10");
  assert.equal(costs({ ...usual, region: "eu-west-1" }, before).total.toFixed(2), "67.00");
  assert.equal(costs({ ...usual, region: "sa-east-1" }, before).total.toFixed(2), "108.59");
  // Every region on the page has a price, and the docs say the same one.
  const dearer = REGIONS.map(([id]) => id).filter((id) => UNITS[id]), cheap = REGIONS.map(([id]) => id).filter((id) => !UNITS[id]);
  assert.deepEqual([dearer.toSorted(), cheap], [Object.keys(UNITS).toSorted(), ["us-east-1", "us-east-2", "us-west-2"]]);
  for (const id of [...dearer, ...cheap]) {
    const row = docs.split("\n").find((l) => l.startsWith("| ") && l.includes(`\`${id}\``)), { total } = costs({ ...usual, region: id }, before), later = costs({ ...usual, region: id }, after).total;
    assert.ok(row?.includes(`| $${(UNITS[id] ?? PRICE.unit).toFixed(2)} | $${Math.round(total)} | $${Math.round(later)} |`), `${id}: ${total} ${later} ${row}`);
  }
});

test("only a version is taken from the list of releases, and nothing when it does not look like one", async () => {
  const says = (body, ok = true) => () => Promise.resolve({ ok, json: async () => { if (body instanceof Error) throw body; return body; } });
  assert.equal(await newest(ADDRESS, says({ version: "v1.2.3", templateUrl: "https://elsewhere.example/x.json" })), "v1.2.3");
  for (const body of [{}, { version: "v1.2" }, { version: "v1.2.3/../x" }, { version: ["v1.2.3"] }, { version: "v1.2.3\n" }, new SyntaxError("not JSON")]) assert.equal(await newest(ADDRESS, says(body)), undefined, JSON.stringify(body));
  assert.equal(await newest(ADDRESS, says({ version: "v1.2.3" }, false)), undefined);
  assert.equal(await newest(ADDRESS, () => Promise.reject(new Error("no network"))), undefined);
});

test("the site may ask the list of releases, and no other bucket", () => {
  const header = readFileSync(new URL("../infra/template.yaml", import.meta.url), "utf8").match(/connect-src ([^;]+);/)[1].split(" ");
  assert.deepEqual(header.filter((s) => s.includes("amazonaws")), [ADDRESS]);
  assert.match(readFileSync(new URL("../pages/privacy.md", import.meta.url), "utf8"), /asks Amazon S3 .+ so S3 sees your network address/);
});

test("the page offers what the template knows, and holds no email field", () => {
  const offered = (name) => [...page.matchAll(new RegExp(`name="${name}" value="([^"]+)"`, "g"))].map((m) => m[1]);
  assert.ok(offered("size").every((v) => v !== "0" && template.DatabaseMin.AllowedValues.includes(v)));
  for (const [name, parameter] of [["standby", "Standby"], ["updates", "AutoUpdate"]]) assert.deepEqual(offered(name).sort(), template[parameter].AllowedValues.toSorted());
  for (const day of template.UpdateDay.AllowedValues) assert.ok(page.includes(`<option value="${day}"`), day);
  assert.ok(REGIONS.some(([id]) => id === REGION));
  assert.doesNotMatch(page, /type="email"|name="email"/);
});

test("each question says whether its answer can be changed later, and the docs say how", () => {
  const says = Object.fromEntries([...page.matchAll(/<fieldset><legend>([^<]+)<\/legend>(.*?)<\/fieldset>/gs)].map(([, title, inside]) => [title, /cannot be changed later/.test(inside) ? "never" : /can change (it|this) later/.test(inside) ? "later" : "nothing"]));
  assert.deepEqual(says, { Region: "never", Address: "later", Size: "later", "Standby copy": "later", Updates: "later", Name: "never" });
  const docs = readFileSync(new URL("../../docs/install.md", import.meta.url), "utf8").split("## Change a setting later")[1].split("\n## ")[0], [later, never] = docs.split("These stay as they were");
  for (const name of ["Hostname", "HostedZone", "DomainCertificateArn", "DatabaseMin", "Standby", "AutoUpdate", "UpdateDay", "UpdateHour", "UpdateTimezone", "Firewall", "AdminEmail"]) assert.ok(template[name] && later.includes(`\`${name}\``), name);
  // Exactly what the install refuses.
  const refused = Object.keys(build({ version: "v1.2.3", program: "a".repeat(64) }).Resources.Enough.Properties).filter((name) => template[name]);
  for (const name of refused) assert.ok(never.includes(`\`${name}\``) && /cannot be changed later/.test(template[name].Description), name);
});
