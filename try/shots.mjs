import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import { mkdirSync } from "node:fs";
const D = process.cwd();
const { chromium } = createRequire(D + "/web/package.json")("@playwright/test");
const out = process.cwd() + "/try/shots"; mkdirSync(out, { recursive: true });
const base = "http://127.0.0.1:4764";
const link = execFileSync(D + "/target/debug/harbor", ["sign-in-link", "grace@example.com", "--name", "Grace Lin", "--url", base]).toString().match(/https?:\/\/\S+/)[0];
const b = await chromium.launch(), c = await b.newContext({ reducedMotion: "reduce" }), page = await c.newPage();
page.setDefaultTimeout(15000);
await page.goto(link); await page.waitForURL((u) => u.pathname !== "/sign-in");
const shoot = async (name) => {
  for (const colorScheme of ["light", "dark"]) for (const width of [1728, 390]) {
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" }); await page.setViewportSize({ width, height: width === 390 ? 844 : 1000 });
    await page.waitForTimeout(250);
    await page.screenshot({ path: `${out}/${name}-${width}-${colorScheme}.png`, fullPage: !name.startsWith("desk") && !name.startsWith("confirm") });
    const over = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (over > 0) console.log(name, width, "scrolls sideways", over);
  }
  await page.emulateMedia({ colorScheme: "light" }); await page.setViewportSize({ width: 1728, height: 1000 });
};
const staff = () => ({ "x-harbor-request": "1", "idempotency-key": crypto.randomUUID() });
const made = await (await page.request.post(base + "/v1/keys", { headers: staff(), data: { name: "Front desk import", permissions: ["imports.run", "people.read", "people.write"] } })).json();
const key = (method, path, data) => fetch(base + path, { method, headers: { "x-api-key": made.key, "idempotency-key": crypto.randomUUID(), ...(data ? { "content-type": "application/json" } : {}) }, body: data && JSON.stringify(data) });
const n = Date.now().toString(36), last = "Hale", mail = (f) => `${f}.${n}@example.com`;
const add = async (p) => (await (await key("POST", "/v1/people", { last_name: last, ...p })).json()).id;
const first = "Noor";
const sql = (text) => execFileSync("psql", [process.env.DATABASE_URL, "-qc", text]);
const gets = (id, email) => sql(`INSERT INTO people.person_contact (id, person_id, kind, value) VALUES (gen_random_uuid(), '${id}', 'email', '${email}')`);
const noor = await add({ first_name: first, birth_date: "1985-04-01", email: mail("noor") }), pia = await add({ first_name: "Pia", birth_date: "2018-02-03" }), twin = await add({ first_name: first, birth_date: "1985-04-01", email: mail("n.hale") });

await page.goto(`${base}/members/${pia}/household`);
await page.getByRole("button", { name: "Add", exact: true }).click();
const dialog = page.getByRole("dialog");
await dialog.getByLabel("Other person").fill(`${first} ${last}`);
await page.getByRole("option", { name: new RegExp(first) }).first().click();
await shoot("desk-1-before");
await dialog.getByRole("button", { name: "Add" }).click();
const tick = dialog.getByLabel(/is the email of/); await tick.first().waitFor();
await shoot("desk-2-question");
await tick.first().check(); await shoot("desk-3-ticked");
await dialog.getByRole("button", { name: "Add" }).click(); await dialog.waitFor({ state: "detached" });
await page.waitForTimeout(400); await shoot("desk-given");
const holder = (await (await key("GET", `/v1/people/${pia}`)).json()).relationships[0].person_id, other = holder === noor ? twin : noor;
await page.goto(`${base}/members/${holder}/merge?with=${other}`); await page.getByText("no person has decided yet").waitFor(); await shoot("merge");

const files = { "harbor.json": JSON.stringify({ format: "harbor-import", version: 1, source: `asks-${n}` }), "people.csv": `id,first_name,last_name,birth_date\nP1,Ines,Reed,1984-03-02\nP2,Milo,Reed,2019-08-11\nP3,Tessa,Reed,2021-05-04\nP4,Otis,Reed,1982-07-07\n`,
  "contacts.csv": `id,person_id,kind,value,is_primary\nC1,P1,email,${mail("ines")},true\nC2,P1,email,${mail("ines.work")},false\nC4,P4,email,${mail("otis")},true\n`, "relationships.csv": "id,from_person_id,to_person_id,kind,rights\nR1,P1,P2,guardian,book_for view\nR2,P1,P3,guardian,book_for view\nR3,P4,P2,guardian,view\n" };
const i = await (await key("POST", "/v1/imports", { files: Object.entries(files).map(([name, t]) => ({ name, size: t.length })) })).json();
for (const [k, t] of Object.values(files).entries()) { const r = await fetch(new URL(i.files[k].url, base), { method: "PUT", headers: { "x-api-key": made.key }, body: t }); if (!r.ok) console.log("put", r.status); }
const until = async (s) => { for (;;) { const now = (await (await key("GET", `/v1/imports/${i.id}`)).json()).state; if (now === s) return; if (now === "failed") throw new Error("import failed"); await new Promise((r) => setTimeout(r, 400)); } };
await key("POST", `/v1/imports/${i.id}/check`); await until("ready"); await key("POST", `/v1/imports/${i.id}/load`, {}); await until("done");
await page.goto(`${base}/move/${i.id}`); await page.getByRole("heading", { name: /for a person to allow/ }).waitFor(); await shoot("import-waiting");
await page.getByLabel(/^Otis Reed can/).check();
gets((await (await key("GET", `/v1/imports/${i.id}/waiting`)).json()).find((r) => r.holder?.name === "Otis Reed").holder.id, mail("otis.old"));
await page.getByRole("button", { name: "Allow 1" }).click(); await page.getByRole("alert").first().waitFor(); await page.waitForTimeout(600); await shoot("import-409-another-email");
const ines = (await (await key("GET", `/v1/imports/${i.id}/waiting`)).json())[0].holder.id;
await page.goto(`${base}/members/${ines}`); await page.getByRole("button", { name: /Change the email/ }).first().click(); await shoot("confirm-an-email");
const byStaff = async (p) => (await (await page.request.post(base + "/v1/people", { headers: staff(), data: p })).json()).id;
for (const [f, l, child, own] of [["Amara", "Lindqvist", "Tomas"], ["Bruno", "Castell", "Livia"], ["Greta", "Holm", "Nils"], ["Ravi", "Anand", "Maya", 1], ["Sofia", "Marsh", "Eli", 1], ["Hana", "Reyes", "Theo"], ["Jonas", "Weller", "Ida"], ["Leila", "Haddad", "Sami"], ["Oscar", "Lund", "Freja"], ["Priya", "Nair", "Dev"], ["Marcus", "Bell", "Ruby"], ["Elena", "Costa", "Rafa"], ["Tomoko", "Abe", "Kenji"], ["Sean", "Doyle", "Finn"]]) {
  const kid = await add({ first_name: child, last_name: l, birth_date: "2017-05-04" }), who = { first_name: f, last_name: l, birth_date: "1984-06-12" }, parent = own ? await byStaff(who) : await add(who);
  const tie = await page.request.post(base + "/v1/relationships", { headers: staff(), data: { from_person_id: parent, to_person_id: kid, kind: "guardian", rights: ["view", "book_for"] } }); if (!tie.ok()) console.log(await tie.text());
  gets(parent, `${f.toLowerCase()}.${l.toLowerCase()}@example.com`);
}
sql(`UPDATE people.relationship SET confirmed = false, rights = '{view,book_for,pick_up}' WHERE from_person_id IN (SELECT id FROM people.person WHERE (first_name, last_name) IN (('Greta','Holm'), ('Ravi','Anand')))`);
const ravi = (await (await key("GET", "/v1/people?search=" + encodeURIComponent("Ravi Anand"))).json()); const raviId = (ravi.items ?? ravi)[0]?.id;
if (raviId) { await page.goto(`${base}/members/${raviId}/household`); await page.getByText("Ask a manager before handing the child over").first().waitFor(); await shoot("household-unconfirmed");
  await page.goto(`${base}/members/${raviId}`); await page.getByText("Ask a manager before handing the child over").first().waitFor(); await shoot("member-parent-unconfirmed");
  const maya = (await (await key("GET", `/v1/people/${raviId}`)).json()).relationships[0].person_id;
  await page.goto(`${base}/members/${maya}`); await page.getByText("Ask a manager before handing the child over").first().waitFor(); await shoot("member-child-unconfirmed"); }
await page.goto(`${base}/developers/new`); await page.getByRole("link", { name: "Confirm them" }).waitFor(); await shoot("add-an-app");
await page.goto(`${base}/settings/member-sign-in`); await page.getByRole("link", { name: "Confirm them" }).waitFor(); await shoot("sign-in-settings");
await page.getByRole("link", { name: "Confirm them" }).click(); await page.getByRole("heading", { name: "Emails and rights" }).waitFor(); await page.waitForTimeout(400); await shoot("list");
await page.getByLabel(/amara/).check(); await page.getByLabel(/greta/).check(); await page.getByRole("button", { name: "Confirm 2" }).click(); await page.getByRole("dialog").waitFor(); await shoot("confirm-two");
await page.getByRole("button", { name: "Cancel" }).click();
for (const box of await page.getByRole("table").getByRole("checkbox").all()) await box.check();
await page.getByRole("button", { name: /^Confirm \d/ }).click(); await page.getByRole("dialog").waitFor(); await shoot("confirm-many"); await page.getByRole("button", { name: /^Show all/ }).click(); await shoot("confirm-many-all");
await page.getByRole("button", { name: "Cancel" }).click(); await page.getByRole("button", { name: /End what Greta/ }).click(); await page.getByRole("dialog").waitFor(); await shoot("confirm-end-a-right");
await page.getByRole("button", { name: "Cancel" }).click(); await page.getByRole("button", { name: /Change the email of Bruno/ }).click(); await page.getByRole("dialog").waitFor(); await shoot("confirm-change");
await page.getByRole("button", { name: "Cancel" }).click();
for (const who of ["amara", "bruno"]) sql(`INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), person_id, 'email', '${who}.old@example.com' FROM people.person_contact WHERE value LIKE '${who}.%' LIMIT 1`);
await page.getByRole("button", { name: /^Confirm \d/ }).click(); await page.getByLabel("How do you know?").fill("Compared with the signed forms"); await page.getByRole("button", { name: "This is right" }).click();
await page.getByRole("group", { name: "Not confirmed" }).waitFor(); await page.waitForTimeout(500); await shoot("list-refused");
// A club that another system runs: one right from its files, one given here.
{ const kid = await byStaff({ first_name: "Juno", last_name: "Vale", birth_date: "2017-05-04" }), ids = [];
  for (const f of ["Marta", "Orla"]) { const p = await byStaff({ first_name: f, last_name: "Vale", birth_date: "1984-06-12" });
    ids.push((await (await page.request.post(base + "/v1/relationships", { headers: staff(), data: { from_person_id: p, to_person_id: kid, kind: "guardian", rights: ["view", "book_for"] } })).json()).id); }
  const [club, move] = [crypto.randomUUID(), crypto.randomUUID()];
  sql(`INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('${club}', 'Saltmarsh', 'America/New_York', 'USD', 'US');
    UPDATE people.person SET home_club_id = '${club}' WHERE last_name = 'Vale';
    INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), '${club}', 'people', 'there');
    INSERT INTO platform.move (id, name, club_id, source, size, switch_on, billing_day) VALUES ('${move}', 'Saltmarsh', '${club}', 'old', 'small', '2030-01-01', 1);
    INSERT INTO platform.import_record (source, file, source_key, target_id, fingerprint, target_version, batch_id) VALUES ('old', 'relationships', 'R1', '${ids[0]}', 'x', 1, '${i.id}')`);
  await page.goto(`${base}/members/${kid}/household`); await page.getByText("Your current system has this right").waitFor(); await shoot("household-followed-club");
  await page.getByRole("button", { name: /End what Orla/ }).click(); await page.getByRole("dialog").waitFor(); await shoot("confirm-end-at-a-followed-club"); }
await b.close(); console.log("done", out);
