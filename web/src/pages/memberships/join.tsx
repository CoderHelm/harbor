import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type FormEvent, useEffect, useState } from "react";
import { useSearchParams } from "react-router";
import api, { ask, Failure } from "../../api";
import { todayAt, useClub } from "../../club";
import { age, date, local, many, money } from "../../format";
import { useGoAfter } from "../../kept";
import { Button, Choose, Columns, DateField, Facts, Failed, Field, Page, PersonField, PickerField, Problem, type Someone, Tick } from "../../ui";
import { addMonths } from "../../ui/dates";
import { among } from "../../lists";
import { AddPerson } from "../members";
import { noPrice, NotForSale, OwnPrice, priced } from "./ask";
import { useAgreements } from "./changes";
import { atFirst, committed, price, useFamily, usePlansForSale, useSettled } from "./data";
import { useCan } from "../billing/shared";
import { NextPayment } from "./effect";
import { useSave, wrongIn } from "./saving";

/** Selling a membership at the desk: who, what, from when, and what it costs, on one page. */
export function Join() {
  const [query] = useSearchParams();
  const go = useGoAfter();
  const start = query.get("person") ?? "";
  const asked = useQuery({ queryKey: ["person", start], queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id: start } } })), enabled: start !== "" }).data;
  const [holder, setHolder] = useState<Someone | null>(null);
  const person = useQuery({ queryKey: ["person", holder?.id], queryFn: () => ask(api.GET("/v1/people/{id}", { params: { path: { id: holder!.id } } })), enabled: holder !== null }).data;
  const family = useFamily(holder?.id ?? "").data;
  const working = useClub();
  const [chosen, setClub] = useState("");
  const club = working.clubs.find((c) => c.id === (chosen || working.id || person?.home_club_id)) ?? (working.clubs.length === 1 ? working.clubs[0] : undefined);
  const [planId, setPlan] = useState("");
  const now = todayAt(working.clubs, club);
  const [picked, setFrom] = useState<string | null>();
  const from = picked === undefined ? now : picked;
  const sale = usePlansForSale(club?.id, from), plans = sale.data ?? [];
  const plan = plans.find((p) => p.id === planId && p.price);
  const what = (p: (typeof plans)[number]) => [p.people_covered > 1 ? `Up to ${p.people_covered} people` : "1 person", committed(p)].join(", ");
  const costs = (p: (typeof plans)[number]) => (p.price ? price(p.price.price_minor, p.price.currency, p.billing_cadence) : "");
  const [covers, setCovers] = useState<Someone[]>([]);
  const [payer, setPayer] = useState<Someone | null>(null);
  const [by, setBy] = useState(false);
  const [own, setOwn] = useState(noPrice);
  const [code, setCode] = useState("");
  const [agreement, setAgreement] = useState("");
  const [reason, setReason] = useState("");
  const [free, setFree] = useState(false);
  const [why, setWhy] = useState("");
  const [adding, setAdding] = useState<{ typed: string; as: "holder" | "covered" }>();
  const agreements = useAgreements(holder?.id ?? "", planId, from ?? now);

  useEffect(() => { if (asked) setHolder({ id: asked.id, name: `${asked.first_name} ${asked.last_name}` }); }, [asked]);
  const home = (family?.homes ?? []).flatMap((h) => h.people).filter((p) => p.person_id !== holder?.id);
  // A child does not pay. Whoever may pay for them does.
  const young = person?.birth_date ? age(person.birth_date) < 18 : false;
  const guardian = young ? family?.ties.find((t) => !t.holds && t.rights.includes("pay_for")) : undefined;
  const pays = payer ?? (young ? guardian && { id: guardian.person_id, name: guardian.name } : holder) ?? null;
  const choose = (p: Someone | null) => { setHolder(p); setCovers([]); setPayer(null); setAgreement(""); };
  const room = (plan?.people_covered ?? 1) - 1;
  const can = useCan(club?.id ?? "");
  const prices = can("memberships.write"), excepts = can("memberships.except");
  const set = by && prices ? priced(own) : {};
  const wish = holder && club && plan && pays && from && set
    ? { plan_id: plan.id, club_id: club.id, holder_id: holder.id, covers: covers.slice(0, room).map((p) => p.id), payer_id: pays.id, starts_on: from, agreement_id: agreements.some((a) => a.id === agreement) ? agreement : null, code: by && prices ? null : code.trim() || null, ...set, ...(free && excepts && { leave_out_joining_fee: "Not said yet" }) } : null;
  const text = wish && JSON.stringify(wish), settled = useSettled(text);
  const quote = useQuery({ queryKey: ["preview", "join", settled], queryFn: () => ask(api.POST("/v1/memberships/preview", { body: JSON.parse(settled!) })), enabled: settled !== null, placeholderData: keepPreviousData, retry: false, staleTime: 0 });
  const q = wish && !quote.error ? quote.data : undefined;
  // The button sells at the price on the page, so it waits until that is the one for what is filled in.
  const ready = q && settled === text && !quote.isPlaceholderData;
  const save = useSave((key) => ask(api.POST("/v1/memberships", { headers: key, body: { ...JSON.parse(text!), reason, shown: q!.plan_price, shown_joining_fee: q!.joining_fee?.amount_minor, ...(free && excepts && { leave_out_joining_fee: why }) } })), () => go(`/members/${holder!.id}`), () => `${holder!.name} joined ${plan!.name}.`);
  const failed = save.error ?? (wish ? quote.error : null);
  const wrong = wrongIn({ error: failed });
  const placed = failed instanceof Failure && ["reason", "price_minor", "price_reason", "approved_by", "covers", "payer_id", "starts_on", "holder_id", "code", "leave_out_joining_fee"].includes(failed.field ?? "");
  const submit = (e: FormEvent) => { e.preventDefault(); if (ready && !save.isPending) save.mutate(undefined, { onError: (e) => { if (e instanceof Failure && e.kind === "price_changed") { void quote.refetch(); void sale.refetch(); } } }); };
  const tick = (p: Someone, on: boolean) => setCovers((c) => (on ? [...c, p] : c.filter((x) => x.id !== p.id)));
  const missing = !holder ? "Choose a member to begin." : !club ? "Choose a club." : !plan ? "Choose a plan to see what it costs." : !pays ? "Choose who pays." : !set ? "Enter the price." : undefined;

  return (
    <Page title="Sell a membership">
      <form onSubmit={submit} noValidate>
        <Columns aside={(
          <div className="quote" aria-live="polite">
            <h2>{plan && holder ? `${plan.name} for ${holder.name}` : "What it costs"}</h2>
            {q ? (
              <Facts rows={[
                ["First payment", <>{money(q.first_minor, q.currency)}{q.first_until && <small>{date(q.starts_on)} to {date(q.first_until)}</small>}{q.company && <small>{q.company} pays {money(q.company_minor, q.currency)}</small>}</>],
                ["Joining fee", q.joining_fee && (q.joining_fee.left_out ? "Left out" : <>{money(q.joining_fee.amount_minor, q.joining_fee.currency)}, paid by {q.joining_fee.paid_by}<small>Once, with the first bill</small></>)],
                ["After that", q.cadence !== "once" && <>{by ? price(q.price_minor, q.currency, q.cadence) : [...atFirst(q.plan_price, q.cadence), price(q.price_minor, q.currency, q.cadence)].join(", then ")}{by && q.plan_price.price_minor !== q.price_minor && <small>The plan is {price(q.plan_price.price_minor, q.currency, q.cadence)}</small>}{!by && q.plan_price.offers.length > 0 && <small>{q.plan_price.offers.join(", ")}</small>}</>],
                ["Next payment", q.outlook.next_payment && q.outlook.next_payment.on > q.starts_on && <NextPayment of={q.outlook.next_payment} currency={q.currency} />],
                ["Commitment", q.commitment_ends_on ? `Until ${date(q.commitment_ends_on)}` : "None"],
                ["To leave", q.notice_days ? `${many(q.notice_days, "day")} notice` : "Any day"],
                ["Can be taken back", `Until ${date(q.cool_off_until)}`],
              ]} />
            ) : <p className="quiet">{missing ?? "Working it out..."}</p>}
            {q?.warnings.map((w) => <p key={w}><Problem>{local(w)}</Problem></p>)}
            {failed && !placed && <Failed error={failed} />}
            <Button type="submit" kind="blue" disabled={!ready} busy={save.isPending}>Start the membership</Button>
          </div>
        )}>
          <div className="join">
            <PersonField label="Member" value={holder} onChange={choose} error={wrong("holder_id")} onAdd={(typed) => setAdding({ typed, as: "holder" })} />
            {working.clubs.length > 8 ? <PickerField label="Club" find={among("clubs", working.clubs.map((c) => ({ id: c.id, name: c.name })))} value={club ? [club.id] : []} onChange={([id]) => setClub(id ?? "")} /> : working.clubs.length > 1 && <Choose label="Club" value={club?.id ?? ""} onChange={(e) => setClub(e.target.value)}><option value="">Choose a club</option>{working.clubs.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}</Choose>}
            {plans.length > 8 ? (
              <PickerField label="Plan" find={among(`plans ${club?.id ?? ""}`, plans.filter((p) => p.price).map((p) => ({ id: p.id, name: p.name, detail: what(p), state: costs(p) })))} value={planId ? [planId] : []} onChange={([id]) => { setPlan(id ?? ""); setAgreement(""); }} />
            ) : (
            <fieldset className="plans">
              <legend>Plan</legend>
              {plans.map((p) => p.price && (
                <label key={p.id}>
                  <input type="radio" name="plan" checked={p.id === planId} onChange={() => { setPlan(p.id); setAgreement(""); }} />
                  <span><strong>{p.name}</strong><small>{what(p)}</small></span>
                  <span>{costs(p)}</span>
                </label>
              ))}
              {sale.error ? <Failed error={sale.error} again={() => void sale.refetch()} /> : club && sale.data && !plans.some((p) => p.price) && <p className="quiet">Nothing is for sale at {club.name} on that day.</p>}
            </fieldset>
            )}
            <NotForSale plans={plans} />
            <DateField label="First day" value={from} onChange={setFrom} from={now} min={addMonths(now, -1)} quick={[{ name: "Today", day: now }, { name: `${date(`${addMonths(now, 1).slice(0, 8)}01`)}`, day: `${addMonths(now, 1).slice(0, 8)}01` }]} error={wrong("starts_on")} />
            {holder && room > 0 && (
              <fieldset>
                <legend>Who else it covers, up to {room} more</legend>
                {home.map((p) => ({ id: p.person_id, name: p.name })).concat(covers.filter((c) => !home.some((h) => h.person_id === c.id))).map((p) => <Tick key={p.id} label={p.name} checked={covers.some((c) => c.id === p.id)} disabled={covers.length >= room && !covers.some((c) => c.id === p.id)} onChange={(e) => tick(p, e.target.checked)} />)}
                {covers.length < room && <PersonField label="Somebody else" optional value={null} onChange={(p) => p && !covers.some((c) => c.id === p.id) && p.id !== holder.id && tick(p, true)} onAdd={(typed) => setAdding({ typed, as: "covered" })} />}
                {wrong("covers") && <p className="wrong">{wrong("covers")}</p>}
              </fieldset>
            )}
            {holder && <PersonField label="Who pays" value={pays} onChange={(p) => setPayer(p)} first={home.map((p) => ({ id: p.person_id, name: p.name }))} error={wrong("payer_id")} hint={young && !guardian ? `${holder.name} is under 18.` : undefined} />}
            {agreements.length > 0 && <Choose label="A company pays a part" value={agreement} onChange={(e) => setAgreement(e.target.value)}><option value="">No</option>{agreements.map((a) => <option key={a.id} value={a.id}>{a.name}, {a.percent}%</option>)}</Choose>}
            {plan && !(by && prices) && <Field label="Code of an offer" optional value={code} onChange={(e) => setCode(e.target.value)} error={wrong("code")} autoComplete="off" maxLength={60} />}
            {plan && club && prices && <Tick label="Another price than the plan has" checked={by} onChange={(e) => setBy(e.target.checked)} />}
            {by && prices && club && <OwnPrice value={own} onChange={setOwn} currency={club.currency} wrong={wrong} />}
            {excepts && q?.joining_fee && <Tick label="Without the joining fee" checked={free} onChange={(e) => setFree(e.target.checked)} />}
            {free && excepts && q?.joining_fee && <Field label="Why without the fee" value={why} onChange={(e) => setWhy(e.target.value)} hint="Kept in Activity." error={wrong("leave_out_joining_fee")} autoComplete="off" maxLength={500} />}
            <Field label="Why they join" value={reason} onChange={(e) => setReason(e.target.value)} hint="Such as a visit, a friend, or coming back." error={wrong("reason")} autoComplete="off" maxLength={500} />
          </div>
        </Columns>
      </form>
      {adding && <AddPerson clubs={working.clubs} club={club?.id ?? ""} typed={adding.typed} onClose={() => setAdding(undefined)} onAdded={(p) => { if (adding.as === "holder") choose(p); else tick(p, true); setAdding(undefined); }} />}
    </Page>
  );
}
