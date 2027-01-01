import { useQuery } from "@tanstack/react-query";
import { Fragment, type ReactNode, useState } from "react";
import { useParams } from "react-router";
import api, { ask, sure, type Schemas } from "../../api";
import { useClock, useToday } from "../../club";
import { date, many, money } from "../../format";
import { Area, Button, Choose, type Col, DateField, Dialog, Empty, Facts, Failed, Field, LinkButton, List, Loading, MoneyField, Now, Page, Section, TextButton, Tick, toast, Views } from "../../ui";
import { useSession } from "../../session";
import { BillingDay, needs } from "./by-itself";
import { BillingDays } from "./days";
import { WorksAgain } from "./works-again";
import { type ClubLine, lastNotice, looked, lookedWord, OneClub, useCan, useDo, useSettings, WhoCan, wrong, Wrong } from "./shared";

type All = Schemas["BillingSettings"];
type Part = Schemas["SettingsPart"];
type Shown = { all: All };

const steps: Record<string, string> = { retry: "Try the card again", message: "Send a message", block: "Check first at the door", person: "Hand it to a person" };
const kinds: Record<string, string> = { asset: "What the club holds", liability: "What the club owes", income: "Income", expense: "Costs", equity: "Brought over" };
const percent = (ppm: number) => `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 4 }).format(ppm / 10_000)}%`;

/** How a club bills. Each part is changed on its own. */
const lacks: Record<string, string> = { provider: "a payment provider", address: "an address for invoices", by_itself: "a decision about monthly billing" };
/** With all clubs chosen: what each still needs. */
const ready = {
  sort: "-missing,name",
  views: [{ id: "all", name: "All" }, { id: "not", name: "Not ready", where: ["missing:empty:no"] }],
  columns: [
    { key: "missing", name: "Status", width: 360, sort: "missing", cell: (c) => (c.missing.length ? `Needs ${new Intl.ListFormat("en").format(c.missing.map((m) => lacks[m] ?? m))}` : <span className="quiet">Ready</span>), phone: "below" },
    { key: "currency", name: "Currency", width: 110, cell: (c) => c.currency },
  ] satisfies Col<ClubLine>[],
};
export function Setup() {
  const { "*": view } = useParams(), held = useSession().data?.permissions;
  if (view === "days") return <BillingDays />;
  const decides = needs.every((n) => held && n in held);
  return <OneClub title="Billing setup" every={{ ...ready, actions: decides && <LinkButton to="/billing-setup/days">Monthly billing</LinkButton> }}>{(club) => <Those key={club.id} club={club} />}</OneClub>;
}

function Those({ club }: { club: Schemas["Club"] }) {
  const { "*": view = "" } = useParams();
  const q = useSettings(club.id);
  const views = [["", "Invoices"], ["provider", "Payment provider"], ["debts", "When somebody owes"], ["accounts", "Accounts and tax"], ["companies", "Companies"], ["journal", "Export"]] as const;
  return (
    <Page title="Billing setup" about={club.name}>
      <Views label="Billing setup" items={views.map(([key, name]) => ({ to: key ? `/billing-setup/${key}` : "/billing-setup", name, end: !key }))} />
      {!["companies", "journal"].includes(view) && <WhoCan to="change this" needs={["settings.manage"]} club={club.id} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : view === "provider" ? <Providers all={q.data} /> : view === "debts" ? <Steps all={q.data} /> : view === "accounts" ? <Accounts all={q.data} /> : view === "companies" ? <Companies /> : view === "journal" ? <Journal club={club} /> : <><BillingDay club={club.id} zone={club.time_zone} /><General all={q.data} /></>}
    </Page>
  );
}

const useSet = (club: string, done: () => void) => useDo((body: Part, key) => sure(() => api.POST("/v1/clubs/{id}/billing", { params: { path: { id: club } }, headers: key, body })), done);

function General({ all }: Shown) {
  const [editing, setEditing] = useState(false), s = all.settings, sets = useCan(all.club_id)("settings.manage");
  return (
    <Section title="Invoices and billing" aside={sets && <TextButton onClick={() => setEditing(true)}>Change</TextButton>}>
      <Facts rows={[
        ["Made out by", s.legal_name ?? all.club], ["Address", s.address && <span className="lines">{s.address}</span>], ["Tax number", s.tax_number], ["Numbers", `${s.invoice_prefix}00001 and ${s.credit_prefix}00001`], ["At the end", s.invoice_note],
        ["Time to pay", s.terms_days ? many(s.terms_days, "day") : "At once"], ["Days of grace", many(s.grace_days, "day")], ["Prices", s.prices_include_tax ? "Include tax" : "Are before tax"],
        ["Booking fees go to", all.accounts.find((a) => a.code === s.fee_ledger_code)?.name ?? s.fee_ledger_code], ["Tax on booking fees", all.tax_categories.find((t) => t.code === (s.fee_tax ?? s.default_tax))?.name],
        ["Refunds by staff", `Up to ${money(s.refund_limit_minor, all.currency)} for each payment`], ["Billing runs", s.approve_runs ? "Wait until somebody approves them" : "Start without approval"],
      ]} />
      {editing && <EditGeneral all={all} onClose={() => setEditing(false)} />}
    </Section>
  );
}

function EditGeneral({ all, onClose }: Shown & { onClose: () => void }) {
  const s = all.settings, [limit, setLimit] = useState<number | null>(s.refund_limit_minor);
  const save = useDo((body: Schemas["SettingsChange"], key) => ask(api.PATCH("/v1/clubs/{id}/billing", { params: { path: { id: all.club_id }, header: { "If-Match": `"${s.version}"` } }, headers: key, body })), () => { toast("Changes saved."); onClose(); });
  const fields = ["invoice_prefix", "credit_prefix", "terms_days", "grace_days", "refund_limit_minor", "fee_tax"], bad = (f: string) => wrong(save.error, f);
  return (
    <Dialog title="Invoices and billing" wide onClose={onClose}>
      <form noValidate onSubmit={(e) => {
        e.preventDefault();
        if (save.isPending) return;
        const f = new FormData(e.currentTarget), get = (n: string) => String(f.get(n) ?? ""), days = (n: string) => Number(get(n).replace(/\D/g, "") || 0);
        save.mutate({ legal_name: get("legal_name"), address: get("address"), tax_number: get("tax_number"), invoice_note: get("invoice_note"), invoice_prefix: get("invoice_prefix"), credit_prefix: get("credit_prefix"), terms_days: days("terms_days"), grace_days: days("grace_days"), prices_include_tax: f.has("prices_include_tax"), approve_runs: f.has("approve_runs"), refund_limit_minor: limit ?? 0, fee_ledger_code: get("fee_ledger_code"), fee_tax: get("fee_tax") });
      }}>
        <div className="two"><Field label="Made out by" optional name="legal_name" defaultValue={s.legal_name ?? ""} placeholder={all.club} /><Field label="Tax number" optional name="tax_number" defaultValue={s.tax_number ?? ""} /></div>
        <Area label="Address" optional rows={2} name="address" defaultValue={s.address ?? ""} />
        <Area label="Printed at the end" optional rows={2} name="invoice_note" defaultValue={s.invoice_note ?? ""} />
        <div className="two"><Field label="Invoice numbers begin with" name="invoice_prefix" defaultValue={s.invoice_prefix} error={bad("invoice_prefix")} /><Field label="Credit notes begin with" name="credit_prefix" defaultValue={s.credit_prefix} error={bad("credit_prefix")} /></div>
        <div className="two"><Field label="Days to pay an invoice" name="terms_days" inputMode="numeric" defaultValue={s.terms_days} error={bad("terms_days")} /><Field label="Days of grace" name="grace_days" inputMode="numeric" defaultValue={s.grace_days} error={bad("grace_days")} hint="Before a late invoice counts as owed." /></div>
        <div className="two">
          <Choose label="Booking fees go to" name="fee_ledger_code" defaultValue={s.fee_ledger_code}>{all.accounts.filter((a) => a.kind === "income").map((a) => <option key={a.code} value={a.code}>{a.name}</option>)}</Choose>
          <Choose label="Tax on booking fees" name="fee_tax" defaultValue={s.fee_tax ?? ""} error={bad("fee_tax")}><option value="">As usual</option>{all.tax_categories.map((t) => <option key={t.code} value={t.code}>{t.name}</option>)}</Choose>
        </div>
        <MoneyField label="Refunds by staff up to" currency={all.currency} value={limit} onChange={setLimit} error={bad("refund_limit_minor")} />
        <div><Tick label="Prices include tax" name="prices_include_tax" defaultChecked={s.prices_include_tax} /><Tick label="Somebody approves each billing run before it starts" name="approve_runs" defaultChecked={s.approve_runs} /></div>
        <Wrong error={save.error} fields={fields} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save changes</Button></footer>
      </form>
    </Dialog>
  );
}

function Providers({ all }: Shown) {
  const at = useClock();
  const [editing, setEditing] = useState<Schemas["ProviderAccount"] | "new">(), sets = useCan(all.club_id)("settings.manage");
  const nameOf = (code: string) => all.provider_kinds.find((k) => k.code === code)?.name ?? code;
  const [again, setAgain] = useState(false);
  const bills = useCan(all.club_id)("billing.write");
  const eventsOf = (code: string) => all.provider_kinds.find((k) => k.code === code)?.events ?? [];
  return (
    <>
      {again && <WorksAgain club={all.club_id} onClose={() => setAgain(false)} />}
      {all.providers.map((p) => (
        <Fragment key={p.id}>
          {p.state === "on" && p.refused && (
            <Now problem title={`Nobody is charged through ${p.name ?? nameOf(p.provider)}`}>
              <p>{p.refused.text} Since {at.moment(p.refused.since, all.club_id)}. What the provider said: {p.refused.said}</p>
              {p.refused.other_clubs.length > 0 && <p>The same key is used at {p.refused.other_clubs.slice(0, 5).join(", ")}{p.refused.other_clubs.length > 5 && ` and ${many(p.refused.other_clubs.length - 5, "other club")}`}.</p>}
              <p>Put the key right, and then say so here.</p>
              {bills && <p><Button onClick={() => setAgain(true)}>The provider accepts it again</Button></p>}
            </Now>
          )}
          <Section title={p.name ?? nameOf(p.provider)} aside={sets && <TextButton onClick={() => setEditing(p)}>Change</TextButton>}>
            <Facts rows={[
              ["Status", p.state === "on" ? "On" : "Off"], ["Provider", nameOf(p.provider)], ["Takes", p.kinds.map((k) => ({ card: "Cards", bank: "Bank debits" })[k] ?? k).join(" and ").replace(" Bank", " bank")], ["Name of the keys", p.key_name],
              ["Last notice", lastNotice(p)], [lookedWord(p.provider), looked(p)], ["Send notices to", p.provider !== "demo" && <code>{`${window.location.origin}/v1/payments/notices/${p.id}`}</code>],
              [`Events to choose at ${nameOf(p.provider)}`, eventsOf(p.provider).length > 0 && eventsOf(p.provider).map((e) => <div key={e}><code>{e}</code></div>)],
            ]} />
          </Section>
        </Fragment>
      ))}
      {!all.providers.length && <p className="quiet">None. Members can pay with cash, checks and wires.</p>}
      {sets && all.provider_kinds.length > 0 && <p className="part"><Button onClick={() => setEditing("new")}>Add a provider</Button></p>}
      {editing && <EditProvider all={all} now={editing === "new" ? undefined : editing} onClose={() => setEditing(undefined)} />}
    </>
  );
}

function EditProvider({ all, now, onClose }: Shown & { now?: Schemas["ProviderAccount"]; onClose: () => void }) {
  const [code, setCode] = useState(now?.provider ?? all.provider_kinds[0]?.code ?? "demo");
  const kind = all.provider_kinds.find((k) => k.code === code), had = now?.settings ?? {};
  const save = useSet(all.club_id, () => { toast("Provider saved."); onClose(); });
  return (
    <Dialog title={now ? "Change the provider" : "Add a provider"} onClose={onClose}>
      <form noValidate onSubmit={(e) => {
        e.preventDefault();
        if (save.isPending) return;
        const f = new FormData(e.currentTarget), get = (n: string) => String(f.get(n) ?? "").trim();
        save.mutate({ provider: { id: now?.id ?? null, provider: code, name: get("name") || null, kinds: ["card", "bank"].filter((k) => f.has(k)), key_name: get("key_name"), settings: Object.fromEntries((kind?.settings ?? []).map((s) => [s.code, get(`set-${s.code}`)])), on: f.has("on") } });
      }}>
        <Choose label="Provider" value={code} disabled={Boolean(now)} onChange={(e) => setCode(e.target.value)}>{all.provider_kinds.map((k) => <option key={k.code} value={k.code}>{k.name}</option>)}</Choose>
        <Field label="Your name for it" optional name="name" defaultValue={now?.name ?? ""} />
        {code !== "demo" && <Field label="Name of the keys" name="key_name" defaultValue={now?.key_name ?? ""} error={wrong(save.error, "key_name")} hint="The name you gave them where they are kept. Never write the key itself here." />}
        {kind?.settings.map((s) => <Field key={s.code} label={s.name} name={`set-${s.code}`} defaultValue={had[s.code] ?? ""} error={wrong(save.error, s.code)} />)}
        <div><Tick label="Takes cards" name="card" defaultChecked={now?.kinds.includes("card") ?? true} /><Tick label="Takes bank debits" name="bank" defaultChecked={now?.kinds.includes("bank") ?? true} /><Tick label="On" name="on" defaultChecked={now ? now.state === "on" : true} /></div>
        <Wrong error={save.error} fields={["key_name"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></footer>
      </form>
    </Dialog>
  );
}

function Steps({ all }: Shown) {
  const [editing, setEditing] = useState(false), sets = useCan(all.club_id)("settings.manage");
  return (
    <Section title="Steps" aside={sets && <TextButton onClick={() => setEditing(true)}>Change</TextButton>}>
      <Facts rows={all.steps.map((s) => [s.after_days ? `After ${many(s.after_days, "day")}` : "At once", <>{steps[s.action]}{s.message && <small className="first-big">{s.message.replace(/_/g, " ")}</small>}</>])} />
      <p className="quiet part">Each step is taken once for a debt, also when you change them. A promise to pay holds them back, and paying ends them.</p>
      {editing && <EditSteps all={all} onClose={() => setEditing(false)} />}
    </Section>
  );
}

function EditSteps({ all, onClose }: Shown & { onClose: () => void }) {
  const [rows, setRows] = useState(all.steps.map((s) => ({ key: s.id, after_days: String(s.after_days), action: s.action, message: s.message ?? "" })));
  const save = useSet(all.club_id, () => { toast("Steps saved."); onClose(); });
  const set = (key: string, part: Partial<(typeof rows)[number]>) => setRows(rows.map((r) => (r.key === key ? { ...r, ...part } : r)));
  return (
    <Dialog title="When somebody owes" wide onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); if (!save.isPending) save.mutate({ steps: rows.map((r) => ({ after_days: Number(r.after_days || 0), action: r.action, message: r.action === "message" ? r.message : null })) }); }}>
        <div className="rows steps">{rows.map((r, n) => (
          <div key={r.key}>
            <Field label="After days" quiet={n > 0} inputMode="numeric" value={r.after_days} onChange={(e) => set(r.key, { after_days: e.target.value.replace(/\D/g, "") })} />
            <Choose label="What happens" quiet={n > 0} value={r.action} onChange={(e) => set(r.key, { action: e.target.value })}>{Object.entries(steps).map(([k, name]) => <option key={k} value={k}>{name}</option>)}</Choose>
            {r.action === "message" ? <Field label="Which message" quiet value={r.message} placeholder="Name of the message" onChange={(e) => set(r.key, { message: e.target.value })} /> : <span />}
            <TextButton aria-label={`Take out step ${n + 1}`} onClick={() => setRows(rows.filter((x) => x.key !== r.key))}>Take out</TextButton>
          </div>
        ))}</div>
        <p><TextButton onClick={() => setRows([...rows, { key: crypto.randomUUID(), after_days: "30", action: "person", message: "" }])}>Add a step</TextButton></p>
        <Wrong error={save.error} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save steps</Button></footer>
      </form>
    </Dialog>
  );
}

function Accounts({ all }: Shown) {
  const [asking, setAsking] = useState<ReactNode>(null), close = () => setAsking(null), sets = useCan(all.club_id)("settings.manage");
  const account = (code: string) => all.accounts.find((a) => a.code === code)?.name ?? code, tax = (code: string) => all.tax_categories.find((t) => t.code === code)?.name ?? code;
  const today = useToday(all.club_id), now = all.tax_rates.filter((r) => !r.ends_on || r.ends_on >= today);
  return (
    <>
      <Section title="Plans"><div className="listed"><List label="Plans" first="Plan" rows={all.plans} id={(p) => p.plan_id} name={(p) => p.plan} open={sets ? (p) => setAsking(<EditPlan all={all} plan={p} onClose={close} />) : undefined} columns={[{ name: "Income goes to", cell: (p) => account(p.ledger_code) }, { name: "Tax", right: true, phone: true, cell: (p) => tax(p.tax_category) }]} /></div></Section>
      <Section title="Tax" aside={sets && <><TextButton onClick={() => setAsking(<EditCategory all={all} onClose={close} />)}>Add a kind of tax</TextButton><TextButton onClick={() => setAsking(<EditRate all={all} onClose={close} />)}>Add a rate</TextButton></>}>
        {now.length ? <Facts rows={now.map((r) => [tax(r.category), <>{r.name}, {percent(r.rate_ppm)}<small>{r.starts_on > today ? `From ${date(r.starts_on)}` : r.ends_on ? `Until ${date(r.ends_on)}` : `Since ${date(r.starts_on)}`}</small></>])} /> : <p className="quiet">No tax is added.</p>}
      </Section>
      {Object.entries(kinds).map(([kind, name]) => {
        const rows = all.accounts.filter((a) => a.kind === kind);
        return rows.length > 0 && <Section key={kind} title={name}><List label={name} rows={rows} id={(a) => a.code} name={(a) => a.name} sub={(a) => a.export_code && `Number ${a.export_code}`} open={sets ? (a) => setAsking(<EditAccount all={all} account={a} onClose={close} />) : undefined} columns={[{ name: "Stands at", right: true, phone: true, cell: (a) => money(kind === "asset" || kind === "expense" ? a.balance_minor : -a.balance_minor || 0, all.currency) }]} /></Section>;
      })}
      {asking}
    </>
  );
}

/** A small form that sends one part of the settings. */
function One({ all, title, children, read, fields = [], onClose }: Shown & { title: string; children: (bad: (field: string) => string | undefined) => ReactNode; read: (get: (name: string) => string) => Part; fields?: string[]; onClose: () => void }) {
  const save = useSet(all.club_id, () => { toast("Saved."); onClose(); });
  return (
    <Dialog title={title} onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); const f = new FormData(e.currentTarget); if (!save.isPending) save.mutate(read((n) => String(f.get(n) ?? "").trim())); }}>
        {children((f) => wrong(save.error, f))}
        <Wrong error={save.error} fields={fields} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></footer>
      </form>
    </Dialog>
  );
}
type Closes = Shown & { onClose: () => void };

const EditPlan = ({ all, plan, onClose }: Closes & { plan: Schemas["PlanAccounting"] }) => (
  <One all={all} title={plan.plan} onClose={onClose} read={(get) => ({ plan: { plan_id: plan.plan_id, ledger_code: get("ledger_code"), tax_category: get("tax_category") } })}>
    {() => <><Choose label="Income goes to" name="ledger_code" defaultValue={plan.ledger_code}>{all.accounts.filter((a) => a.kind === "income").map((a) => <option key={a.code} value={a.code}>{a.name}</option>)}</Choose><Choose label="Tax" name="tax_category" defaultValue={plan.tax_category}>{all.tax_categories.map((t) => <option key={t.code} value={t.code}>{t.name}</option>)}</Choose></>}
  </One>
);
const codeOf = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^[^a-z]+|_+$/g, "").slice(0, 40);
const EditCategory = ({ all, onClose }: Closes) => (
  <One all={all} title="Add a kind of tax" fields={["name", "code"]} onClose={onClose} read={(get) => ({ tax_category: { code: codeOf(get("name")), name: get("name") } })}>{(bad) => <Field label="Name" name="name" error={bad("name") ?? bad("code")} />}</One>
);
const EditRate = ({ all, onClose }: Closes) => {
  const today = useToday(all.club_id);
  return <One all={all} title="Add a rate" fields={["name", "rate_ppm", "starts_on"]} onClose={onClose} read={(get) => ({ tax_rate: { category: get("category"), name: get("name"), rate_ppm: Math.round(Number(get("rate").replace(",", ".")) * 10_000), starts_on: get("starts_on") } })}>
    {(bad) => <><Choose label="Kind of tax" name="category">{all.tax_categories.filter((t) => t.code !== "none").map((t) => <option key={t.code} value={t.code}>{t.name}</option>)}</Choose><div className="two"><Field label="Name" name="name" placeholder="State" error={bad("name")} hint="Printed on the invoice." /><Field label="Percent" name="rate" inputMode="decimal" error={bad("rate_ppm")} /></div><DateField label="From" name="starts_on" from={today} start={today} error={bad("starts_on")} hint="A new rate with the same name takes over on this day." /></>}
  </One>;
};
const EditAccount = ({ all, account, onClose }: Closes & { account: Schemas["LedgerAccount"] }) => (
  <One all={all} title={account.name} fields={["name"]} onClose={onClose} read={(get) => ({ account: { code: account.code, name: get("name"), export_code: get("export_code") || null } })}>
    {(bad) => <><Field label="Name" name="name" defaultValue={account.name} error={bad("name")} /><Field label="Number in your accounting" optional name="export_code" defaultValue={account.export_code ?? ""} /></>}
  </One>
);

function Journal({ club }: { club: Schemas["Club"] }) {
  const today = useToday(club.id);
  const [first, setFrom] = useState<string | null>(), [last, setTo] = useState<string | null>();
  const from = first === undefined ? `${today.slice(0, 8)}01` : first, to = last === undefined ? today : last;
  const query = { club_id: club.id, from: from ?? "", to: to ?? "" };
  const q = useQuery({ queryKey: ["billing", "journal", query], enabled: Boolean(from && to), queryFn: () => ask(api.GET("/v1/billing/journal", { params: { query } })) });
  return (
    <Section title="By account and day">
      <div className="search"><DateField label="From" value={from} onChange={setFrom} /><DateField label="To" value={to} onChange={setTo} /></div>
      {q.error ? <Failed error={q.error} /> : !q.data ? <Loading rows={6} /> : !q.data.length ? <p className="quiet">Nothing was booked on these days.</p> : (
        <>
          <p><a className="button plain" href={`/v1/billing/journal.csv?${new URLSearchParams(query)}`} download>Download as CSV</a></p>
          <List label="Journal" first="Account" rows={q.data} id={(r) => r.entry_date + r.code} name={(r) => r.name} sub={(r) => r.export_code} short={(r) => <>{date(r.entry_date)}{r.credit_minor > 0 && <>, credit {money(r.credit_minor, r.currency)}</>}</>} columns={[{ name: "Day", cell: (r) => date(r.entry_date) }, { name: "Debit", right: true, phone: true, cell: (r) => (r.debit_minor ? money(r.debit_minor, r.currency) : null) }, { name: "Credit", right: true, cell: (r) => (r.credit_minor ? money(r.credit_minor, r.currency) : null) }]} />
        </>
      )}
    </Section>
  );
}

type Paying = Schemas["PayingCompany"];

/** What the bills of companies say and where they go. The rest of a company is on its own page. */
function Companies() {
  const [changing, setChanging] = useState<Paying>(), writes = useCan(null)("billing.write");
  const q = useQuery({ queryKey: ["billing", "companies"], queryFn: () => ask(api.GET("/v1/billing/companies")) });
  if (q.error) return <Failed error={q.error} again={() => q.refetch()} />;
  if (!q.data) return <Loading rows={5} />;
  if (!q.data.length) return <Empty title="No companies yet">Add one under Members, and set here where its bills go.</Empty>;
  return (
    <>
      <WhoCan to="change where bills go" needs={["billing.write"]} club={null} />
      <List label="Companies" first="Company" rows={q.data} id={(c) => c.id} name={(c) => c.name} sub={(c) => c.bill_email ?? c.contact_email ?? "No email for its bills"} open={writes ? setChanging : undefined} columns={[
        { name: "Pays for", right: true, cell: (c) => many(c.members, "membership") },
        { name: "Owes", right: true, phone: true, cell: (c) => (c.currency ? money(c.owes_minor, c.currency) : null) },
      ]} />
      {changing && <CompanyBills company={changing} onClose={() => setChanging(undefined)} />}
    </>
  );
}

function CompanyBills({ company: c, onClose }: { company: Paying; onClose: () => void }) {
  const save = useDo((body: Schemas["CompanyBilling"], key) => ask(api.PUT("/v1/companies/{id}/billing", { params: { path: { id: c.id }, header: { "If-Match": `"${c.version}"` } }, headers: key, body })), onClose);
  return (
    <Dialog title={`Bills to ${c.name}`} onClose={onClose}>
      <form noValidate onSubmit={(e) => {
        e.preventDefault();
        const f = new FormData(e.currentTarget), get = (name: string) => String(f.get(name) ?? "").trim() || null;
        if (!save.isPending) save.mutate({ address: get("address"), tax_number: get("tax_number"), bill_email: get("bill_email") });
      }}>
        <Area label="Address" optional name="address" rows={3} defaultValue={c.address ?? ""} error={wrong(save.error, "address")} />
        <Field label="Tax number" optional name="tax_number" defaultValue={c.tax_number ?? ""} error={wrong(save.error, "tax_number")} />
        <Field label="Email for its bills" optional type="email" name="bill_email" defaultValue={c.bill_email ?? ""} hint={c.contact_email ? `Without one they go to ${c.contact_email}.` : undefined} error={wrong(save.error, "bill_email")} />
        <Wrong error={save.error} fields={["address", "tax_number", "bill_email"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save</Button></footer>
      </form>
    </Dialog>
  );
}
