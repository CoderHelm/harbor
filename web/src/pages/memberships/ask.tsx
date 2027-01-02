import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { createContext, type FormEvent, type ReactNode, type RefObject, useContext, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { date, local } from "../../format";
import { useKept, useOpen } from "../../kept";
import { Bone, Button, Choose, DateField, Dialog, Field, MoneyField, Problem, TextButton, Tick, toast } from "../../ui";
import { type Held, type PlanForSale, seen, useChoices, useFresh, useSettled, useUndo, type Wanted } from "./data";
import { useCan, WhoCan } from "../billing/shared";
import { WhatChanges } from "./effect";

export type Wish = { on?: string | null; change: Wanted };
const list = new Intl.ListFormat(undefined, { type: "conjunction" });
/** What is wrong with one field, by its name in the API. */
export type Wrong = (field: string) => string | undefined;

/** A row that is named by its date says nothing here, so only the others are named. */
function moreBelow(below: string[]) {
  const names = below.filter((name) => !/\d/.test(name)).map((name) => name.toLowerCase());
  return names.length ? `More below: ${list.format(names)}` : "More below";
}

/** The rows of an outcome that are out of sight below the buttons, by name. */
function useBelow(form: RefObject<HTMLFormElement | null>, shown: unknown) {
  const [below, setBelow] = useState<string[]>([]);
  useEffect(() => {
    const scroller = form.current?.closest("dialog"), buttons = form.current?.querySelector("footer");
    if (!scroller || !buttons) return;
    const look = () => {
      const edge = buttons.getBoundingClientRect().top;
      const names = [...(form.current?.querySelectorAll(".outcome dl > div") ?? [])].filter((row) => row.getBoundingClientRect().bottom > edge + 1).map((row) => row.querySelector("dt")!.textContent!);
      setBelow((was) => (was.join() === names.join() ? was : names));
    };
    look();
    const size = new ResizeObserver(look);
    size.observe(form.current!); size.observe(scroller);
    scroller.addEventListener("scroll", look, { passive: true });
    return () => { size.disconnect(); scroller.removeEventListener("scroll", look); };
  }, [form, shown]);
  return below;
}

const Strict = createContext<(() => void) | undefined>(undefined);
/** Around changes made where nobody goes against the rules, whatever their role allows, such as the front desk. */
export const ByTheRules = ({ onDone, children }: { /** Called after each save, also when the form was closed before the answer. */ onDone: () => void; children: ReactNode }) => <Strict value={onDone}>{children}</Strict>;
/** Whether an exception is offered here to whoever is signed in. */
export function useExcepts(club: string) {
  const can = useCan(club)("memberships.except");
  return !useContext(Strict) && can;
}

/** Who can go against the terms, and where. */
export function WhoMay({ held }: { held: Held }) {
  const can = useCan(held.club_id)("memberships.except");
  if (can) return <p className="quiet">You can do it against the terms on <Link className="link" to={`/members/${held.holder_id ?? held.payer_id}`}>the member's page</Link>.</p>;
  return <WhoCan to="do it against the terms" needs={["memberships.except"]} club={held.club_id} />;
}

/** Why somebody leaves or freezes is chosen from a list, so that it can be counted. */
const listedFor = (kind: string | undefined) => (kind === "freeze" ? "for_freezing" : kind && ["cancel", "buy_out", "cool_off"].includes(kind) ? "for_leaving" : undefined);

/**
 * One change to a membership: its fields, what it would do, the reason, and the button that does it.
 * `wish` is null while something still has to be filled in.
 */
export function Change({ held, title, button, wish, said, onClose, children }: {
  held: Held; title: string; button: string; wish: Wish | null; /** Said once it is saved. */ said?: (effect: Schemas["Effect"]) => string; onClose: () => void; children?: (wrong: Wrong) => ReactNode;
}) {
  const form = useRef<HTMLFormElement>(null);
  const [reason, setReason] = useState("");
  const [chosen, setChosen] = useState("");
  const [waive, setWaive] = useState(false);
  const [tried, setTried] = useState(false);
  const excepts = useExcepts(held.club_id);
  const fresh = useFresh(), open = useOpen(), onDone = useContext(Strict);
  const undo = useUndo();
  const what = listedFor(wish?.change.kind), choices = useChoices(), reasons = choices?.reasons.filter((r) => what && r[what]) ?? [];
  const why = reasons.find((r) => r.id === chosen);
  const text = wish && JSON.stringify({ on: wish.on ?? null, ...wish.change });
  const settled = useSettled(text);
  const effect = useQuery({
    queryKey: ["preview", held.id, settled], enabled: settled !== null, placeholderData: keepPreviousData, retry: false, staleTime: 0,
    queryFn: () => ask(api.POST("/v1/memberships/{id}/changes/preview", { params: { path: { id: held.id } }, body: JSON.parse(settled!) })),
  });
  // The button saves what is shown, so it waits until the two are the same.
  const shown = wish && !effect.error ? effect.data : undefined;
  const ready = shown && settled === text && !effect.isPlaceholderData;
  const below = useBelow(form, shown);
  const save = useKept(
    (_: void, key) => sure(() => api.POST("/v1/memberships/{id}/changes", { params: seen(held.id, shown!.version), headers: key, body: { ...JSON.parse(text!), reason, reason_id: why?.id ?? null, waive, shown: shown!.plan_price } })),
    (made) => {
      fresh();
      if (made.state === "waiting") toast("Sent for approval. Nothing changes until somebody approves it.");
      else toast(said?.(shown!) ?? `${made.title}, from ${date(made.on)}.`, () => undo(made));
      if (open()) onClose();
      onDone?.();
    },
    (e) => { if (e instanceof Failure && (e.status === 412 || e.kind === "price_changed")) void effect.refetch(); },
  );
  const failed = (save.error ?? (wish ? effect.error : null)) as Error | null;
  const [placed] = useState(() => new Set<string>(["reason", "reason_id", "waive"]));
  const wrong: Wrong = (field) => { placed.add(field); return failed instanceof Failure && failed.field === field ? local(failed.message) : undefined; };
  const fields = children?.(wrong);
  const loose = failed && !(failed instanceof Failure && failed.field && placed.has(failed.field)) ? local(failed.message) : undefined;
  const submit = (e: FormEvent) => { e.preventDefault(); if (ready && !save.isPending && (choices || !what)) { setTried(true); if (!reasons.length || why) save.mutate(); } };
  return (
    <Dialog title={title} wide onClose={onClose}>
      <form ref={form} onSubmit={submit} noValidate onChange={() => save.error && save.reset()}>
        {fields}
        {reasons.length ? (
          <div className="two">
            <Choose label="Reason" value={why?.id ?? ""} onChange={(e) => setChosen(e.target.value)} error={wrong("reason_id") ?? (tried && !why ? "Choose a reason." : undefined)}><option value="">Choose</option>{reasons.map((r) => <option key={r.id} value={r.id}>{r.name}</option>)}</Choose>
            <Field label="Note" optional value={reason} onChange={(e) => setReason(e.target.value)} error={wrong("reason")} maxLength={500} autoComplete="off" />
          </div>
        ) : what && !choices ? <Bone width="100%" /> : <Field label="Reason" value={reason} onChange={(e) => setReason(e.target.value)} error={wrong("reason")} maxLength={500} autoComplete="off" />}
        <div className="outcome" aria-busy={wish !== null && !ready}>
          {shown ? <WhatChanges effect={shown} /> : wish && !failed ? <p className="quiet">Working it out...</p> : !wish && <p className="quiet">Fill in the rest to see what it does.</p>}
          {loose && <p role="alert"><Problem>{loose}</Problem></p>}
          {loose && failed instanceof Failure && failed.kind === "no_price" && <p><Link className="link" to={`/plans/plan/${held.plan_id}`}>Open {held.plan}</Link></p>}
        </div>
        {shown?.needs_waiver && !excepts && <WhoMay held={held} />}
        {shown?.needs_waiver && excepts && <div><Tick label="Do it anyway, against the terms" checked={waive} onChange={(e) => setWaive(e.target.checked)} />{shown.second_person && <p className="quiet">This goes far enough against the rules that somebody else has to approve it first ({shown.second_person}).</p>}{wrong("waive") && <p className="wrong">Tick this to go ahead.</p>}</div>}
        <footer>
          {below.length > 0 && <TextButton onClick={() => form.current!.querySelector(".outcome dl > div:last-child")!.scrollIntoView({ block: "nearest" })}>{moreBelow(below)}</TextButton>}
          <Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={save.isPending} disabled={!ready || (shown.needs_waiver && !excepts)}>{shown?.second_person ? "Send for approval" : button}</Button>
        </footer>
      </form>
    </Dialog>
  );
}

export type Own = { price_minor: number | null; price_reason: string; approved_by: string | null };
export const noPrice: Own = { price_minor: null, price_reason: "", approved_by: null };

/** A price set by hand. One at no cost needs somebody who approved it. */
export function OwnPrice({ value, onChange, currency, wrong }: { value: Own; onChange: (own: Own) => void; currency: string; wrong: Wrong }) {
  const choices = useChoices();
  const why = choices?.price_reasons.find((r) => r.code === value.price_reason);
  const pick = (code: string) => { const free = choices?.price_reasons.find((r) => r.code === code)?.is_free; onChange({ ...value, price_reason: code, price_minor: free ? 0 : value.price_minor, approved_by: free ? value.approved_by : null }); };
  return (
    <>
      <div className="two">
        <Choose label="Kind of price" value={value.price_reason} onChange={(e) => pick(e.target.value)} error={wrong("price_reason")}><option value="">Choose</option>{choices?.price_reasons.map((r) => <option key={r.code} value={r.code}>{r.name}</option>)}</Choose>
        <MoneyField label="Price" currency={currency} value={value.price_minor} onChange={(price_minor) => onChange({ ...value, price_minor })} error={wrong("price_minor")} />
      </div>
      {(why?.is_free || value.price_minor === 0) && (
        <Choose label="Approved by" value={value.approved_by ?? ""} onChange={(e) => onChange({ ...value, approved_by: e.target.value || null })} error={wrong("approved_by")}><option value="">Choose</option>{choices?.approvers.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}</Choose>
      )}
    </>
  );
}
/** Plans that cannot be sold there on that day, why not, and where to put it right. */
export const NotForSale = ({ plans }: { plans: PlanForSale[] }) =>
  plans.map((p) => p.why && <p key={p.id} className="quiet">{local(p.why)} <Link className="link" to={`/plans/plan/${p.id}`}>Open {p.name}</Link></p>);

/** Whole enough to ask for. */
export const priced = (own: Own) => (own.price_minor === null || !own.price_reason ? null : { price_minor: own.price_minor, price_reason: own.price_reason, approved_by: own.approved_by });

/** The first day of a change. Never before today, unless `back` says how far. */
export const From = ({ held, value, onChange, wrong, back, quick, label = "From" }: { held: Held; value: string | null; onChange: (day: string | null) => void; wrong: Wrong; back?: string; quick?: { name: string; day: string }[]; label?: string }) =>
  <DateField label={label} value={value} onChange={onChange} from={held.today} min={back ?? held.today} quick={quick} error={wrong("on")} />;
