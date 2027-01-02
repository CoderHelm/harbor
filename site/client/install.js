// The questions of /install/ and the link they make. Nothing is sent anywhere: the answers go into the
// address of the AWS console, which only the visitor's own browser opens. test/install.test.mjs reads this file too.

/** What AWS charges in us-east-1, as docs/costs.md works it out. The firewall has a new price from February 2027. */
export const PRICE = { unit: 0.12, hours: 730, firewall: 11, firewallLater: 7.3, secrets: 0.8, alarms: 4.5 };
/** A unit of the database for an hour where it costs more, from AWS's own price lists. Only in São Paulo do the alarms cost more too. */
export const UNITS = {
  "ca-central-1": 0.14, "eu-west-1": 0.14, "eu-west-2": 0.14, "eu-west-3": 0.14, "eu-central-1": 0.14, "eu-north-1": 0.14,
  "ap-northeast-1": 0.15, "ap-south-1": 0.18, "ap-northeast-2": 0.2, "ap-southeast-1": 0.2, "ap-southeast-2": 0.2, "sa-east-1": 0.25,
};
const ALARMS = { "sa-east-1": 6.08 };
const VERSION = /^v\d+\.\d+\.\d+$/;
const HOST = /^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
const ZONE = /^Z[A-Z0-9]{1,31}$/;
const CERTIFICATE = /^arn:aws[a-z-]*:acm:us-east-1:[0-9]{12}:certificate\/[0-9a-f-]+$/;
const FIRST = "us-east-1";

/** What is wrong with the answers, by the field it is about. */
export function wrong(a) {
  const out = {};
  if (!/^[a-z][a-z0-9]{0,14}$/.test(a.stage)) out.stage = "Use up to 15 lower case letters and digits, starting with a letter.";
  if (a.address === "aws") return out;
  if (!HOST.test(a.host)) out.host = "Write only the address, such as harbor.example.com.";
  if (a.address === "zone" && a.region !== FIRST) out.zone = "Harbor can make the certificate only in us-east-1. Choose that region, or make a certificate yourself and choose the third answer.";
  else if (a.address === "zone" && !ZONE.test(a.zone)) out.zone = "The id starts with Z, followed by capital letters and digits.";
  if (a.address === "certificate" && !CERTIFICATE.test(a.certificate)) out.certificate = "Paste the whole ARN. It has to be of a certificate in us-east-1.";
  return out;
}

/** Every setting this page decides. The email is typed in AWS, and what is not here keeps the template's own answer. */
export function parameters(a) {
  return {
    Stage: a.stage,
    Hostname: a.address === "aws" ? "" : a.host,
    HostedZone: a.address === "zone" ? a.zone : "",
    DomainCertificateArn: a.address === "certificate" ? a.certificate : "",
    AccountInNames: "off",
    Firewall: "on",
    DatabaseMin: a.size,
    Standby: a.standby,
    AutoUpdate: a.updates,
    UpdateDay: a.day,
    UpdateHour: a.hour,
    UpdateTimezone: a.timezone,
  };
}

export const templateAt = (releases, version) => `${releases}/${version}/harbor.json`;

/** AWS's own form for opening a new stack with everything filled in. */
export function launchLink(a, releases, version) {
  const query = [["templateURL", templateAt(releases, version)], ["stackName", `harbor-${a.stage}`], ...Object.entries(parameters(a)).map(([k, v]) => [`param_${k}`, v])];
  return `https://${a.region}.console.aws.amazon.com/cloudformation/home?region=${a.region}#/stacks/create/review?${query.map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join("&")}`;
}

/** The fixed parts of a month, in dollars. */
export function costs(a, now = Date.now()) {
  const firewall = now < Date.UTC(2027, 1, 1) ? PRICE.firewall : PRICE.firewallLater;
  const one = Number(a.size) * (UNITS[a.region] ?? PRICE.unit) * PRICE.hours;
  const parts = [["Database", one], ...(a.standby === "on" ? [["Standby copy", one]] : []), ["Firewall", firewall], ["Secrets", PRICE.secrets], ["Alarms", ALARMS[a.region] ?? PRICE.alarms]];
  return { parts, total: parts.reduce((sum, [, n]) => sum + n, 0) };
}

/** The newest release, or nothing. Only its number is taken, and only when it looks like one. */
export async function newest(releases, get = fetch) {
  try {
    const reply = await get(`${releases}/latest.json`, { cache: "no-cache", credentials: "omit", referrerPolicy: "no-referrer", signal: AbortSignal.timeout(10_000) });
    const { version } = reply.ok ? await reply.json() : {};
    return typeof version === "string" && VERSION.test(version) ? version : undefined;
  } catch {
    return undefined;
  }
}

const dollars = (n) => `$${n.toFixed(2)}`;

function start(form) {
  const { releases } = form.dataset, at = (id) => document.getElementById(id), touched = new Set();
  let version, looked = false;
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  if (/^(UTC|[A-Za-z_]+(\/[A-Za-z0-9_+-]+)+)$/.test(zone)) form.elements.timezone.value = zone;
  const read = () => {
    const a = Object.fromEntries(new FormData(form));
    return { ...a, host: a.host.trim().toLowerCase(), zone: a.zone.trim(), certificate: a.certificate.trim(), stage: a.stage.trim() };
  };

  function show() {
    const a = read(), bad = wrong(a), { parts, total } = costs(a);
    for (const box of form.querySelectorAll("[data-when]")) { const [name, value] = box.dataset.when.split(" "); box.hidden = a[name] !== value; }
    for (const id of ["stage", "host", "zone", "certificate"]) {
      // Said once a field was left, or when it was sent with something else.
      const text = bad[id] && (touched.has(id) || (id === "zone" && a.region !== FIRST)) ? bad[id] : "", field = at(id);
      at(`${id}-wrong`).textContent = text;
      if (text) field.setAttribute("aria-invalid", "true"); else field.removeAttribute("aria-invalid");
    }
    at("elsewhere").hidden = a.region === FIRST;
    at("parts").replaceChildren(...parts.map(([name, n]) => { const row = document.createElement("div"), dt = document.createElement("dt"), dd = document.createElement("dd"); dt.textContent = name; dd.textContent = dollars(n); row.append(dt, dd); return row; }));
    at("total").textContent = dollars(total);
    at("target").hidden = a.address !== "certificate";
    const ready = version && !Object.keys(bad).length, link = at("launch"), off = at("launch-off");
    link.hidden = !ready;
    off.hidden = Boolean(ready);
    if (ready) link.href = launchLink(a, releases, version); else link.removeAttribute("href");
    at("state").textContent = !looked ? "Looking for the newest release." : !version ? "The newest release could not be found, so this button is off. You can install from a terminal instead." : ready ? `Opens AWS with Harbor ${version}, in ${a.region}.` : "Answer the questions about the address and the name first.";
    // Without a release there is no template to check, and no version to name.
    at("check").hidden = !version;
    if (version) for (const out of document.querySelectorAll("[data-version]")) out.textContent = out.dataset.version.replaceAll("VERSION", version);
    at("terminal").textContent = `npx -y github:CoderHelm/harbor --region ${a.region}${bad.stage ? "" : ` --name ${a.stage}`}`;
  }

  form.addEventListener("input", show);
  form.addEventListener("focusout", (e) => { if (e.target.value) touched.add(e.target.id); show(); });
  form.addEventListener("submit", (e) => e.preventDefault());
  at("launch-off").addEventListener("click", () => {
    for (const id of ["stage", "host", "zone", "certificate"]) touched.add(id);
    show();
    form.querySelector("[aria-invalid]")?.focus();
  });
  form.classList.add("ready");
  show();
  newest(releases).then((found) => { version = found; looked = true; show(); });
}

const form = globalThis.document?.getElementById("questions");
if (form) start(form);
