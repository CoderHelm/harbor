import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useMemo, useState } from "react";
import { useParams } from "react-router";
import api, { ask, sure, type Schemas } from "../../api";
import { useToday } from "../../club";
import { among } from "../../lists";
import { ago, count, date, many, money } from "../../format";
import { Area, Button, Choose, type Column, DateField, Dialog, Empty, Facts, Failed, Field, List, Loading, MoneyField, Page, PickerField, Problem, Search, Section, TextButton, Tick, toast, Views } from "../../ui";
import { type ClubLine, OneClub, useCan, useDo, useSettings, WhoCan, wrong, Wrong } from "./shared";

type All = Schemas["BillingSettings"];
type Part = Schemas["SettingsPart"];
type Shown = { all: All };
type Product = Schemas["ProductAccount"];

const steps: Record<string, string> = { retry: "Try the card again", message: "Send a message", block: "Check first at the door", person: "Hand it to a person" };
const kinds: Record<string, string> = { asset: "What the club holds", liability: "What the club owes", income: "Income", expense: "Costs", equity: "Brought over" };
const percent = (ppm: number) => `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 4 }).format(ppm / 10_000)}%`;

/** How a club bills. Each part is changed on its own. */
const lacks: Record<string, string> = { provider: "a payment provider", address: "an address for invoices" };
/** With all clubs chosen: what each still needs. */
const ready = (clubs: ClubLine[]) => {
  const not = clubs.filter((c) => c.missing.length).length;
  return {
    about: not ? `${count(not)} of ${many(clubs.length, "club")} ${not === 1 ? "is" : "are"} not ready to bill.` : `All ${many(clubs.length, "club")} are ready to bill.`,
    columns: [
      ...(new Set(clubs.map((c) => c.currency)).size > 1 ? [{ name: "Currency", cell: (c: ClubLine) => c.currency }] : []),
      { name: "Status", phone: true, cell: (c) => (c.missing.length ? `Needs ${c.missing.map((m) => lacks[m] ?? m).join(" and ")}` : "Ready") },
    ] satisfies Column<ClubLine>[],
  };
};
export const Setup = () => <OneClub title="Billing setup" every={ready}>{(club) => <Those key={club.id} club={club} />}</OneClub>;

function Those({ club }: { club: Schemas["Club"] }) {
  const { "*": view = "" } = useParams();
  const q = useSettings(club.id);
  const views = [["", "Invoices"], ["provider", "Payment provider"], ["debts", "When somebody owes"], ["accounts", "Accounts and tax"], ["companies", "Companies"], ["journal", "Export"]] as const;
  return (
    <Page title="Billing setup" about={club.name}>
      <Views label="Billing setup" items={views.map(([key, name]) => ({ to: key ? `/billing-setup/${key}` : "/billing-setup", name, end: !key }))} />
      {!["companies", "journal"].includes(view) && <WhoCan to="change this" needs={["settings.manage"]} club={club.id} />}
      {q.error ? <Failed error={q.error} again={() => q.refetch()} /> : !q.data ? <Loading rows={8} /> : view === "provider" ? <Providers all={q.data} /> : view === "debts" ? <Steps all={q.data} /> : view === "accounts" ? <Accounts all={q.data} /> : view === "companies" ? <Companies /> : view === "journal" ? <Journal club={club} /> : <General all={q.data} />}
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
        ["Booking fees are sold as", all.products.find((p) => p.product_id === s.fee_product_id)?.product], ["Booking fees go to", !s.fee_product_id && (all.accounts.find((a) => a.code === s.fee_ledger_code)?.name ?? s.fee_ledger_code)], ["Tax on booking fees", !s.fee_product_id && all.tax_categories.find((t) => t.code === (s.fee_tax ?? s.default_tax))?.name],
        ["Refunds by staff", `Up to ${money(s.refund_limit_minor, all.currency)} for each payment`], ["Billing runs", s.approve_runs ? "Somebody else approves each one" : "Start without approval"],
      ]} />
      {editing && <EditGeneral all={all} onClose={() => setEditing(false)} />}
    </Section>
  );
}

function EditGeneral({ all, onClose }: Shown & { onClose: () => void }) {
  const s = all.settings, [limit, setLimit] = useState<number | null>(s.refund_limit_minor), [fee, setFee] = useState(s.fee_product_id ?? "");
  const fees = useMemo(() => among(`fees ${all.club_id}`, all.products.filter((p) => p.kind === "fee").map((p) => ({ id: p.product_id, name: p.product, detail: p.not_yet, can: !p.not_yet }))), [all]);
  const save = useDo((body: Schemas["SettingsChange"], key) => ask(api.PATCH("/v1/clubs/{id}/billing", { params: { path: { id: all.club_id }, header: { "If-Match": `"${s.version}"` } }, headers: key, body })), () => { toast("Changes saved."); onClose(); });
  const fields = ["invoice_prefix", "credit_prefix", "terms_days", "grace_days", "refund_limit_minor", "fee_tax", "fee_product_id"], bad = (f: string) => wrong(save.error, f);
  return (
    <Dialog title="Invoices and billing" wide onClose={onClose}>
      <form noValidate onSubmit={(e) => {
        e.preventDefault();
        if (save.isPending) return;
        const f = new FormData(e.currentTarget), get = (n: string) => String(f.get(n) ?? ""), days = (n: string) => Number(get(n).replace(/\D/g, "") || 0);
        save.mutate({ legal_name: get("legal_name"), address: get("address"), tax_number: get("tax_number"), invoice_note: get("invoice_note"), invoice_prefix: get("invoice_prefix"), credit_prefix: get("credit_prefix"), terms_days: days("terms_days"), grace_days: days("grace_days"), prices_include_tax: f.has("prices_include_tax"), approve_runs: f.has("approve_runs"), refund_limit_minor: limit ?? 0, fee_product_id: fee, ...(fee ? {} : { fee_ledger_code: get("fee_ledger_code"), fee_tax: get("fee_tax") }) });
      }}>
        <div className="two"><Field label="Made out by" optional name="legal_name" defaultValue={s.legal_name ?? ""} placeholder={all.club} /><Field label="Tax number" optional name="tax_number" defaultValue={s.tax_number ?? ""} /></div>
        <Area label="Address" optional rows={2} name="address" defaultValue={s.address ?? ""} />
        <Area label="Printed at the end" optional rows={2} name="invoice_note" defaultValue={s.invoice_note ?? ""} />
        <div className="two"><Field label="Invoice numbers begin with" name="invoice_prefix" defaultValue={s.invoice_prefix} error={bad("invoice_prefix")} /><Field label="Credit notes begin with" name="credit_prefix" defaultValue={s.credit_prefix} error={bad("credit_prefix")} /></div>
        <div className="two"><Field label="Days to pay an invoice" name="terms_days" inputMode="numeric" defaultValue={s.terms_days} error={bad("terms_days")} /><Field label="Days of grace" name="grace_days" inputMode="numeric" defaultValue={s.grace_days} error={bad("grace_days")} hint="Before a late invoice counts as owed." /></div>
        <PickerField label="Booking fees are sold as" optional empty="No fee of the products" find={fees} value={fee ? [fee] : []} onChange={([id = ""]) => setFee(id)} error={bad("fee_product_id")} hint="Its account and tax count for late cancels and no shows." />
        {!fee && <div className="two">
          <Choose label="Booking fees go to" name="fee_ledger_code" defaultValue={s.fee_ledger_code}>{all.accounts.filter((a) => a.kind === "income").map((a) => <option key={a.code} value={a.code}>{a.name}</option>)}</Choose>
          <Choose label="Tax on booking fees" name="fee_tax" defaultValue={s.fee_tax ?? ""} error={bad("fee_tax")}><option value="">As usual</option>{all.tax_categories.map((t) => <option key={t.code} value={t.code}>{t.name}</option>)}</Choose>
        </div>}
        <MoneyField label="Refunds by staff up to" currency={all.currency} value={limit} onChange={setLimit} error={bad("refund_limit_minor")} />
        <div><Tick label="Prices include tax" name="prices_include_tax" defaultChecked={s.prices_include_tax} /><Tick label="Somebody else approves each billing run" name="approve_runs" defaultChecked={s.approve_runs} /></div>
        <Wrong error={save.error} fields={fields} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending}>Save changes</Button></footer>
      </form>
    </Dialog>
  );
}

function Providers({ all }: Shown) {
  const [editing, setEditing] = useState<Schemas["ProviderAccount"] | "new">(), sets = useCan(all.club_id)("settings.manage");
  const nameOf = (code: string) => all.provider_kinds.find((k) => k.code === code)?.name ?? code;
  return (
    <>
      {all.providers.map((p) => (
        <Section key={p.id} title={p.name ?? nameOf(p.provider)} aside={sets && <TextButton onClick={() => setEditing(p)}>Change</TextButton>}>
          <Facts rows={[
            ["Status", p.state === "on" ? "On" : "Off"], ["Provider", nameOf(p.provider)], ["Takes", p.kinds.map((k) => ({ card: "Cards", bank: "Bank debits" })[k] ?? k).join(" and ").replace(" Bank", " bank")], ["Name of the keys", p.key_name],
            ["Last notice", p.last_notice_at ? ago(p.last_notice_at) : p.provider === "demo" ? null : <Problem>None yet</Problem>], ["Send notices to", p.provider !== "demo" && <code>{`${window.location.origin}/v1/payments/notices/${p.id}`}</code>],
          ]} />
        </Section>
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
  const chosen = Boolean(all.settings.default_chosen_at);
  const today = useToday(all.club_id), now = all.tax_rates.filter((r) => !r.ends_on || r.ends_on >= today);
  return (
    <>
      <Section title="Usually" aside={sets && <TextButton onClick={() => setAsking(<EditUsual all={all} onClose={close} />)}>{chosen ? "Change" : "Choose"}</TextButton>}>
        {!chosen && <Problem>Nobody has chosen how this club is taxed.</Problem>}
        <Facts rows={[["Income goes to", account(all.settings.default_ledger_code)], ["Tax", tax(all.settings.default_tax)]]} />
      </Section>
      <Products all={all} account={account} tax={tax} open={sets ? (p) => setAsking(<EditProduct all={all} product={p} onClose={close} />) : undefined} />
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

const sold: Record<string, string> = { plan: "Memberships", pack: "Session packs", service: "Services", fee: "Fees", retail: "Shop items" };
const from: Record<Product["from"], string> = { club: "Set for this club", product: "From the product", default: "As usual" };

/** Everything the club sells, and where each answer comes from. */
function Products({ all, account, tax, open }: Shown & { account: (code: string) => string; tax: (code: string) => string; open?: (p: Product) => void }) {
  const [text, setText] = useState(""), [shown, setShown] = useState(50);
  const wanted = text.trim().toLowerCase(), rows = all.products.filter((p) => `${p.product} ${sold[p.kind]}`.toLowerCase().includes(wanted));
  const lacking = all.products.filter((p) => p.not_yet).length;
  return (
    <Section title="Products">
      {lacking > 0 && <Problem>{many(lacking, "product")} {lacking === 1 ? "needs" : "need"} an account or a tax.</Problem>}
      {all.products.length > 10 && <Search label="Find a product" hint="Name or kind" value={text} onChange={(t) => { setText(t); setShown(50); }} />}
      <div className="listed"><List label="Products" first="Product" rows={rows.toSorted((a, b) => Number(Boolean(b.not_yet)) - Number(Boolean(a.not_yet))).slice(0, shown)} id={(p) => p.product_id} name={(p) => p.product} sub={(p) => p.not_yet ?? sold[p.kind]} open={open} columns={[{ name: "Income goes to", cell: (p) => account(p.ledger_code) }, { name: "Tax", phone: true, cell: (p) => tax(p.tax_category) }, { name: "Chosen", right: true, cell: (p) => from[p.from] }]} /></div>
      {rows.length > shown && <p><TextButton onClick={() => setShown(shown + 100)}>Show more of {count(rows.length)}</TextButton></p>}
      {!rows.length && <p className="quiet" role="status">{wanted ? "Nothing by that name." : "Nothing is published yet."}</p>}
    </Section>
  );
}

const incomes = (all: All) => all.accounts.filter((a) => a.kind === "income").map((a) => <option key={a.code} value={a.code}>{a.name}</option>);
const taxes = (all: All) => all.tax_categories.map((t) => <option key={t.code} value={t.code}>{t.name}</option>);

function EditProduct({ all, product: p, onClose }: Closes & { product: Product }) {
  const [own, setOwn] = useState(p.from === "club");
  return (
    <One all={all} title={p.product} fields={["ledger_code", "tax_category"]} onClose={onClose} read={(get) => ({ product: { product_id: p.product_id, ledger_code: own ? get("ledger_code") : null, tax_category: own ? get("tax_category") : null } })}>
      {(bad) => <>
        <Tick label={`Decide it for ${all.club}`} checked={own} onChange={(e) => setOwn(e.target.checked)} />
        {own ? <><Choose label="Income goes to" name="ledger_code" defaultValue={p.ledger_code} error={bad("ledger_code")}>{incomes(all)}</Choose><Choose label="Tax" name="tax_category" defaultValue={p.tax_category} error={bad("tax_category")}>{taxes(all)}</Choose></> : <p className="quiet">What the product says counts, and what is usual here when it says nothing.</p>}
      </>}
    </One>
  );
}

function EditUsual({ all, onClose }: Closes) {
  const s = all.settings, chosen = Boolean(s.default_chosen_at);
  const save = useDo((body: Schemas["SettingsChange"], key) => ask(api.PATCH("/v1/clubs/{id}/billing", { params: { path: { id: all.club_id }, header: { "If-Match": `"${s.version}"` } }, headers: key, body })), () => { toast("Saved."); onClose(); });
  const [tax, setTax] = useState(chosen ? s.default_tax : "");
  return (
    <Dialog title="Usually" onClose={onClose}>
      <form noValidate onSubmit={(e) => { e.preventDefault(); const f = new FormData(e.currentTarget); if (tax && !save.isPending) save.mutate({ default_ledger_code: String(f.get("default_ledger_code")), default_tax: tax }); }}>
        <p className="quiet">For whatever is sold when neither the club nor the product says something else.</p>
        <Choose label="Income goes to" name="default_ledger_code" defaultValue={s.default_ledger_code} error={wrong(save.error, "ledger_code")}>{incomes(all)}</Choose>
        <Choose label="Tax" value={tax} onChange={(e) => setTax(e.target.value)} error={wrong(save.error, "default_tax")}>{!chosen && <option value="">Choose</option>}{taxes(all)}</Choose>
        <Wrong error={save.error} fields={["ledger_code", "default_tax"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" disabled={!tax} busy={save.isPending}>Save</Button></footer>
      </form>
    </Dialog>
  );
}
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
