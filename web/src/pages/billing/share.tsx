import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { Link, useParams } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { date, every, local, momentIn, money } from "../../format";
import { useZone } from "../../club";
import { Button, Choose, DateField, Dialog, Empty, Facts, Failed, Field, LinkButton, Loading, MoneyField, Page, type Someone, PersonField, Problem, Section, Sum, TextButton, toast } from "../../ui";
import { addDays } from "../../ui/dates";
import { useSettled } from "../memberships/data";
import "../memberships/memberships.css";
import { apart } from "./apart";
import { useCan, useDo, WhoCan } from "./shared";

type Shares = Schemas["MembershipShares"];
type Part = Schemas["SharePart"];
type Wish = Schemas["SplitWish"];

const REST = 1_000_000;
const percent = (ppm: number) => `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 4 }).format(ppm / 10_000)}%`;
const each = (cadence: string) => (cadence === "yearly" ? "a year" : cadence === "monthly" ? "a month" : "of the price");
export const howMuch = (p: { share_ppm?: number | null; amount_minor?: number | null }, currency: string, cadence?: string) =>
  p.share_ppm === REST ? "Whatever is left" : p.share_ppm ? `${percent(p.share_ppm)} of the price` : `${money(p.amount_minor ?? 0, currency)}${cadence ? ` ${each(cadence)}` : ", a fixed amount"}`;
const days = (from: string, to?: string | null) => (to ? `${date(from)} to ${date(to)}` : `From ${date(from)}`);

const and = (names: string[]) => new Intl.ListFormat(undefined, { type: "conjunction" }).format([...new Set(names)]);
/** What somebody pays who takes whatever the others leave, by name. */
const left = (others: string[]) => (others.length ? `What is left after ${and(others)}` : "All of it");

/** Everybody who pays for one membership, and the way to change it. */
export function SharePage() {
  const { id = "" } = useParams();
  const q = useQuery({ queryKey: ["billing", "shares", id], queryFn: () => ask(api.GET("/v1/memberships/{id}/shares", { params: { path: { id } } })) });
  const zone = useZone(q.data?.club_id);
  const [doing, setDoing] = useState<ReactNode>(), writes = useCan(q.data?.club_id ?? "")("billing.write");
  if (q.error instanceof Failure && [400, 404].includes(q.error.status)) return <Page title="Not found"><Empty title="This membership doesn't exist" action={<LinkButton to="/members">Go to members</LinkButton>} /></Page>;
  if (q.error) return <Page title="Who pays"><Failed error={q.error} again={() => q.refetch()} /></Page>;
  if (!q.data) return <Page title="Who pays"><Loading rows={5} /></Page>;
  const s = q.data, c = s.currency, close = () => setDoing(undefined);
  const parts = s.parts.filter((p) => !p.ends_on || p.ends_on >= s.opens_on);
  const rest = parts.find((p) => p.share_ppm === REST);
  const others = [...s.agreements.map((a) => ({ ...a, payer: a.company })), ...parts.filter((p) => p !== rest)];
  const names = others.map((o) => o.payer ?? "Unknown"), all = left(names), later = all[0]!.toLowerCase() + all.slice(1);
  const own = !rest ? all
    : rest.starts_on > s.opens_on ? `${all} until ${date(addDays(rest.starts_on, -1))}, then nothing${rest.ends_on ? ` until ${date(rest.ends_on)}, and then ${later} again` : ""}`
    : rest.ends_on ? `Nothing until ${date(rest.ends_on)}, then ${later}` : "Nothing";
  const beside = rest && others.filter((o) => (!o.ends_on || o.ends_on >= rest.starts_on) && (!rest.ends_on || o.starts_on <= rest.ends_on)).map((o) => o.payer ?? "Unknown");
  const bill = s.bills[0];
  const next = (name?: string | null) => {
    const theirs = bill?.payers.find((p) => p.payer === name);
    return theirs && <small>{money(theirs.total_minor, c)} of the bill of {date(bill!.on)}</small>;
  };
  return (
    <Page title="Who pays" about={<span>{s.person_id ? <Link className="link" to={`/members/${s.person_id}`}>{s.member}</Link> : "Nobody"}{`, ${s.plan} at ${s.club}. ${money(s.price_minor, c)} ${every[s.cadence] ?? ""}`.trimEnd()}.</span>} actions={writes && <Button kind="main" onClick={() => setDoing(<Pays shares={s} onClose={close} />)}>Add a payer</Button>}>
      <WhoCan to="change who pays" needs={["billing.write"]} club={s.club_id} />
      <Section title="Payers">
        <div className="payers"><Facts rows={[
          [s.payer ?? "Its own payer", <>{own}{next(s.payer)}</>],
          ...s.agreements.map((a): [string, ReactNode] => [a.company, <>{percent(a.basis_points * 100)} of the price, by an agreement{next(a.company)}<small>{days(a.starts_on, a.ends_on)}</small></>]),
          ...parts.map((p): [string, ReactNode] => [p.payer ?? "Unknown", (
            <span className="method" key={p.id}>
              <span>{p === rest ? left(beside!) : howMuch(p, c, s.cadence)}{next(p.payer)}<small>{days(p.starts_on, p.ends_on)}{p.note && `. ${p.note}`}</small></span>
              {writes && <span className="links">
                <TextButton aria-label={`Change what ${p.payer} pays`} onClick={() => setDoing(<Pays shares={s} part={p} onClose={close} />)}>Change</TextButton>
                <TextButton aria-label={`${p.starts_on >= s.opens_on ? "Remove" : "End"} the part of ${p.payer}`} onClick={() => setDoing(<Ends shares={s} part={p} onClose={close} />)}>{p.starts_on >= s.opens_on ? "Remove" : "End"}</TextButton>
              </span>}
            </span>
          )]),
        ]} /></div>
        {s.billed_until && <p className="quiet part">Billed until {date(s.billed_until)}. Days already billed don't change.</p>}
      </Section>
      <Section title="Next bills">{s.bills.length ? <div className="half"><Bills shares={s} /></div> : <p className="quiet">Nothing more is billed for this membership.</p>}</Section>
      {s.changes.length > 0 && (
        <Section title="Changes">
          <Facts rows={s.changes.map((h) => [zone ? momentIn(h.at, zone) : "", <>{said[h.what]?.(h.payer ?? "Somebody") ?? h.what}{h.by && ` by ${h.by}`}<small>{howMuch(h, c, s.cadence)}{h.starts_on && `. ${days(h.starts_on, h.ends_on)}`}{h.note && `. ${h.note}`}</small></>])} />
        </Section>
      )}
      {doing}
    </Page>
  );
}

const said: Record<string, (who: string) => string> = { added: (w) => `${w} added`, changed: (w) => `Part of ${w} changed`, ended: (w) => `Part of ${w} ended`, removed: (w) => `${w} removed` };

/** What each one pays, bill by bill, for this membership alone. */
function Bills({ shares: s, before }: { shares: Shares; /** The bills without what is being asked. */ before?: Shares["bills"] }) {
  return s.bills.map((b, n) => {
    const less = before ? apart(before, b) : 0;
    return <div key={b.on} className="part">
      <h3>{n ? `From ${date(b.on)}` : date(b.on)}</h3>
      <Sum lines={b.payers.map((p): [ReactNode, ReactNode] => [
        <>{p.payer ?? "Unknown"}{(p.lines.length > 1 || p.tax_minor !== 0) && <small>{[...p.lines.map((l) => `${local(l.description)} ${money(l.net_minor, s.currency)}`), p.tax_minor !== 0 && `Tax ${money(p.tax_minor, s.currency)}`].filter(Boolean).join(", ")}</small>}</>,
        money(p.total_minor, s.currency),
      ])} total={["Total", money(b.total_minor, s.currency)]} />
      {less !== 0 && <p className="quiet">Tax is rounded on each bill, so the total is {money(Math.abs(less), s.currency)} {less > 0 ? "less" : "more"} than one bill.</p>}
    </div>;
  });
}

/** Asks what a wish would do while it is filled in. The button saves what is shown, so it waits until the two are the same. */
function usePreview(wish: Wish | null) {
  const text = wish && JSON.stringify(wish), settled = useSettled(text);
  const q = useQuery({
    queryKey: ["split-preview", settled], enabled: settled !== null, placeholderData: keepPreviousData, retry: false, staleTime: 0, gcTime: 0,
    queryFn: () => ask(api.POST("/v1/billing/splits/preview", { body: JSON.parse(settled!) as Wish })),
  });
  const shown = wish && !q.error ? q.data : undefined;
  return { shown, error: wish ? q.error : null, ready: Boolean(shown && settled === text && !q.isPlaceholderData) };
}

function Outcome({ shown, before, waits, ready, error, placed }: { shown?: Shares; before: Shares["bills"]; waits: boolean; ready: boolean; error: unknown; placed: string[] }) {
  const loose = error && !(error instanceof Failure && error.field && placed.includes(error.field));
  return (
    <div className="outcome" aria-busy={waits && !ready}>
      {loose ? <p role="alert"><Problem>{local((error as Error).message)}</Problem></p> : error ? null : shown ? shown.bills.length ? <Bills shares={shown} before={before} /> : <p className="quiet">Nothing more is billed for this membership.</p>
        : <p className="quiet">{waits ? "Calculating..." : "Fill in the rest to see what each one pays."}</p>}
    </div>
  );
}

type By = "amount" | "percent" | "rest";
const fields = ["person_id", "company_id", "share_ppm", "amount_minor", "starts_on", "from", "ends_on", "note"];

/** A new part, or other terms for one from a day on. */
function Pays({ shares: s, part, onClose }: { shares: Shares; part?: Part; onClose: () => void }) {
  const sees = useCan(s.club_id)("billing.read");
  const companies = useQuery({ queryKey: ["billing", "companies"], queryFn: () => ask(api.GET("/v1/billing/companies")), enabled: !part && sees });
  const [kind, setKind] = useState<"person" | "company">(part?.company_id ? "company" : "person");
  const [person, setPerson] = useState<Someone | null>(null), [company, setCompany] = useState("");
  const [by, setBy] = useState<By>(part?.share_ppm ? (part.share_ppm === REST ? "rest" : "percent") : "amount");
  const [amount, setAmount] = useState<number | null>(part?.amount_minor ?? null);
  const [share, setShare] = useState(part?.share_ppm && part.share_ppm !== REST ? String(part.share_ppm / 10_000) : "");
  const [from, setFrom] = useState<string | null>(part && part.starts_on > s.opens_on ? part.starts_on : s.opens_on), [to, setTo] = useState<string | null>(part?.ends_on ?? null);
  const [note, setNote] = useState(part?.note ?? "");
  const way = kind === "company" ? "amount" : by, typed = Number(share.trim().replace(/%$/, "").replace(",", "."));
  const ppm = share.trim() && typed > 0 && typed < 100 ? Math.round(typed * 10_000) : null;
  const much = way === "rest" ? { share_ppm: REST } : way === "percent" ? ppm && { share_ppm: ppm } : amount !== null && { amount_minor: amount };
  const who = kind === "person" ? person && { person_id: person.id } : company && { company_id: company };
  const terms = much && from ? { ...much, ends_on: to, note: note.trim() || null } : null;
  const wish: Wish | null = !terms ? null : part ? { split_id: part.id, change: { from: from!, ...terms } } : who ? { add: { membership_id: s.membership_id, ...who, starts_on: from!, ...terms } } : null;
  const { shown, error, ready } = usePreview(wish);
  const name = part?.payer ?? (kind === "person" ? person?.name : companies.data?.find((c) => c.id === company)?.name) ?? "They";
  const save = useDo((w: Wish, key) => (w.change
    ? sure(() => api.POST("/v1/billing/splits/{id}", { params: { path: { id: part!.id }, header: { "If-Match": `"${part!.version}"` } }, headers: key, body: w.change! }))
    : sure(() => api.POST("/v1/billing/splits", { headers: key, body: w.add! }))), () => { toast(`${name} pays ${way === "rest" ? "the rest" : "a part"} from ${date(from!)}.`); onClose(); });
  const failed = save.error ?? error;
  const wrong = (...at: string[]) => (failed instanceof Failure && failed.field && at.includes(failed.field) ? local(failed.message) : undefined);
  const tooMuch = share.trim() && ppm === null ? "Enter a percent above 0 and below 100. For all of it, choose The rest." : undefined;
  return (
    <Dialog title={part ? `What ${part.payer} pays` : "Add a payer"} wide onClose={onClose}>
      <form noValidate onChange={() => save.error && save.reset()} onSubmit={(e) => { e.preventDefault(); if (ready && !save.isPending) save.mutate(wish!); }}>
        {!part && (
          <div className="two">
            <Choose label="Who pays" value={kind} onChange={(e) => setKind(e.target.value as typeof kind)}><option value="person">A person</option>{sees && <option value="company">A company</option>}</Choose>
            {kind === "person" ? <PersonField label="Person" value={person} onChange={setPerson} error={wrong("person_id")} />
              : <Choose label="Company" value={company} onChange={(e) => setCompany(e.target.value)} error={wrong("company_id")}><option value="">Choose</option>{companies.data?.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
          </div>
        )}
        <div className="two">
          {kind === "person" && <Choose label="How much" value={by} onChange={(e) => setBy(e.target.value as By)} error={way === "rest" ? wrong("share_ppm", "amount_minor") : undefined}><option value="amount">A fixed amount</option><option value="percent">A percent of the price</option><option value="rest">The rest</option></Choose>}
          {way === "amount" && <MoneyField label={s.cadence === "once" ? "Amount" : `Amount ${each(s.cadence)}`} currency={s.currency} value={amount} onChange={setAmount} error={wrong("amount_minor", "share_ppm")} hint={kind === "company" ? "For a percent, let the company pay by an agreement on the membership." : undefined} />}
          {way === "percent" && <Field label="Percent" inputMode="decimal" autoComplete="off" value={share} onChange={(e) => setShare(e.target.value)} error={tooMuch ?? wrong("share_ppm", "amount_minor")} />}
        </div>
        <div className="two">
          <DateField label={part ? "Pays this from" : "First day"} value={from} onChange={setFrom} min={part && part.starts_on > s.opens_on ? part.starts_on : s.opens_on} from={s.opens_on} error={wrong("starts_on", "from")} hint="Applies to each bill that starts on or after this day." />
          <DateField label="Last day" optional value={to} onChange={setTo} min={from ?? s.opens_on} from={from ?? s.opens_on} error={wrong("ends_on")} />
        </div>
        <Field label="Note" optional value={note} onChange={(e) => setNote(e.target.value)} maxLength={200} autoComplete="off" error={wrong("note")} />
        <Outcome shown={shown} before={s.bills} waits={wish !== null} ready={ready} error={failed} placed={part ? fields.filter((f) => !["person_id", "company_id"].includes(f)) : fields.filter((f) => f !== (kind === "person" ? "company_id" : "person_id"))} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!ready}>{part ? "Save" : "Add"}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Ends a part on a day. One that no bill was made for is taken away. */
function Ends({ shares: s, part: p, onClose }: { shares: Shares; part: Part; onClose: () => void }) {
  const never = p.starts_on >= s.opens_on, least = s.billed_until && s.billed_until > p.starts_on ? s.billed_until : p.starts_on;
  const [last, setLast] = useState<string | null>(least);
  const wish: Wish | null = never ? { split_id: p.id, end: {} } : last ? { split_id: p.id, end: { ends_on: last } } : null;
  const { shown, error, ready } = usePreview(wish);
  const save = useDo((w: Wish, key) => sure(() => api.POST("/v1/billing/splits/{id}/end", { params: { path: { id: p.id } }, headers: key, body: w.end! })), () => { toast(never ? `${p.payer} no longer pays a part.` : `${p.payer} pays until ${date(last!)}.`); onClose(); });
  const failed = save.error ?? error;
  return (
    <Dialog title={`${p.payer} stops paying`} wide onClose={onClose}>
      <form noValidate onChange={() => save.error && save.reset()} onSubmit={(e) => { e.preventDefault(); if (ready && !save.isPending) save.mutate(wish!); }}>
        {never ? <p>This part has not been billed yet, so it will be removed.</p>
          : <DateField label="Last day" value={last} onChange={setLast} min={least} max={p.ends_on ?? undefined} from={least} hint="Applies to each bill that starts on or before this day." error={failed instanceof Failure && failed.field === "ends_on" ? local(failed.message) : undefined} />}
        <Outcome shown={shown} before={s.bills} waits={wish !== null} ready={ready} error={failed} placed={never ? [] : ["ends_on"]} />
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!ready}>{never ? "Remove" : "End"}</Button></footer>
      </form>
    </Dialog>
  );
}
