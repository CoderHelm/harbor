import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import api, { ask, Failure, type Schemas, sure } from "../../api";
import { useClub } from "../../club";
import { count, many, momentIn } from "../../format";
import { among } from "../../lists";
import { useSession } from "../../session";
import { Button, Choose, Empty, Failed, Field, Icon, Loading, Page, PickerField, Section, Tick, toast } from "../../ui";
import { hourOf, needs, nth } from "./by-itself";
import { rightsOf, useDo, wrong, Wrong } from "./shared";

type Row = Schemas["ClubBillingDay"];
type Terms = Schemas["DecideBillingDays"];
/** So many clubs are named before somebody asks for all of them. */
const FEW = 8;

const why: Record<string, string> = {
  decided: "Decided otherwise already", no_account: "No payment account is on", refused: "The payment provider refuses the club", other_system: "Another system charges the members", closed: "The club is closed", same: "Nothing changes there",
};
const by = (d: Schemas["BillingDay"] | null | undefined) => (!d ? "Not decided" : d.bills ? `The ${nth(d.day)} at ${hourOf(d.hour)}` : "A person starts it");

/** These can be changed all the same, each on a press of its own. */
const may = ["decided", "no_account", "refused"];

/** Decides for many clubs at once who bills them, and on which day. What it will change is shown before it is saved. */
export function BillingDays() {
  const { clubs } = useClub(), held = useSession().data?.permissions;
  // Whoever may decide at some clubs only is asked about those only.
  const mine = useMemo(() => clubs.filter((c) => c.state !== "closed" && needs.every((n) => held?.[n] === null || held?.[n]?.includes(c.id))), [clubs, held]);
  const regions = useQuery({ queryKey: ["billing", "regions"], queryFn: () => ask(api.GET("/v1/regions")), staleTime: 300_000 });
  const inside = useMemo(() => clubsOf(regions.data ?? [], new Set(mine.map((c) => c.id))), [regions.data, mine]);
  const find = useMemo(() => among("billing days", [
    ...(regions.data ?? []).filter((r) => inside.get(r.id)?.length).map((r) => ({ id: `region:${r.id}`, name: r.name, detail: many(inside.get(r.id)!.length, "club"), group: "regions" })),
    ...mine.map((c) => ({ id: c.id, name: c.name, group: "clubs" })),
  ]), [regions.data, inside, mine]);

  const [picked, setPicked] = useState<string[] | null>(null), [bills, setBills] = useState(true), [day, setDay] = useState("1"), [at, setAt] = useState(6), [also, setAlso] = useState<string[]>([]);
  const chosen = picked ? [...new Set(picked.flatMap((p) => (p.startsWith("region:") ? inside.get(p.slice(7)) ?? [] : [p])))] : mine.map((c) => c.id);
  const n = Number(day), fine = !bills || (n >= 1 && n <= 28), ready = fine && chosen.length > 0;
  const terms: Terms = { clubs: chosen.toSorted(), bills, ...(bills && { day: n, hour: at }), also: also.toSorted() };
  const look = useQuery({ queryKey: ["billing", "days", JSON.stringify(terms)], queryFn: () => sure(() => api.POST("/v1/billing/by-itself/look", { body: terms })), enabled: ready, placeholderData: (was) => was, staleTime: 0 });
  // What is shown for the choice of a moment ago is not what would be saved.
  const its = ready ? look.data : undefined, now = its && !look.isPlaceholderData && !look.isFetching ? its : undefined;
  const save = useDo((body: Terms, key) => sure(() => api.POST("/v1/billing/by-itself", { headers: key, body })), (done) => toast(`Saved for ${many(done.changes.length, "club")}.`));
  useEffect(() => { if (save.error instanceof Failure && save.error.kind === "look_first") void look.refetch(); }, [save.error]);
  const change = (set: () => void) => { set(); if (save.error) save.reset(); };

  if (held && clubs.length > 0 && !mine.length) return <Page title="Monthly billing"><Empty title="You cannot change this">Ask somebody whose role has {rightsOf(needs)}.</Empty></Page>;
  return (
    <Page title="Monthly billing" about="Choose who bills your clubs, and on which day.">
      <form className="billing-days" noValidate onSubmit={(e) => { e.preventDefault(); if (now?.changes.length && !save.isPending) save.mutate({ ...terms, seen: now.seen }); }}>
        <div className="choice">
          <fieldset className="right-group">
            <legend>Clubs</legend>
            <Tick label={mine.length === clubs.length ? "All clubs" : `All ${count(mine.length)} clubs you may decide for`} checked={!picked} onChange={(e) => change(() => setPicked(e.target.checked ? null : []))} />
            {picked && <PickerField label="These clubs and regions" many find={find} value={picked} onChange={(ids) => change(() => setPicked(ids))} hint={picked.some((p) => p.startsWith("region:")) ? `${many(chosen.length, "club")} in all` : undefined} />}
          </fieldset>
          <fieldset className="right-group">
            <legend>Every month</legend>
            <label className="tick"><input type="radio" name="bills" checked={bills} onChange={() => change(() => setBills(true))} />Harbor bills by itself</label>
            <label className="tick"><input type="radio" name="bills" checked={!bills} onChange={() => change(() => setBills(false))} />A person starts the billing</label>
          </fieldset>
          {bills && <div className="two">
            <Field label="Day of the month" name="day" inputMode="numeric" value={day} onChange={(e) => change(() => setDay(e.target.value.replace(/\D/g, "").slice(0, 2)))} error={wrong(look.error, "day") ?? (day && !fine ? "From 1 to 28." : undefined)} />
            <Choose label="Hour" name="hour" value={at} onChange={(e) => change(() => setAt(Number(e.target.value)))} hint="On the clock of each club">{Array.from({ length: 24 }, (_, h) => <option key={h} value={h}>{hourOf(h)}</option>)}</Choose>
          </div>}
        </div>
        <Section title={now ? `${many(now.changes.length, "club")} will change` : "What will change"}>
          {!ready ? <p className="quiet">{chosen.length ? "Choose a day from 1 to 28." : "Choose at least one club."}</p>
            : look.error ? <Failed error={look.error} again={() => look.refetch()} />
            : !its ? <Loading rows={6} />
            : <div className={now ? undefined : "old"} aria-busy={!now}>
                {its.changes.length > 0 ? <Clubs key={its.seen} rows={its.changes} /> : <p>Nothing changes at these clubs.</p>}
                {(its.left_out.length > 0 || also.length > 0) && <LeftOut rows={its.left_out} also={also} onAlso={(w) => change(() => setAlso(also.includes(w) ? also.filter((a) => a !== w) : [...also, w]))} />}
              </div>}
          <Wrong error={save.error} />
          <footer className="actions"><Button type="submit" kind="main" busy={save.isPending} disabled={!now?.changes.length}>{now?.changes.length ? `Save for ${many(now.changes.length, "club")}` : "Save"}</Button></footer>
        </Section>
      </form>
    </Page>
  );
}

/** The clubs of each region, with those of the regions inside it. */
function clubsOf(regions: Schemas["Region"][], among: Set<string>) {
  const of = (id: string, seen: string[]): string[] => (seen.includes(id) ? [] : regions.flatMap((r) => (r.id === id ? r.clubs : r.inside === id ? of(r.id, [...seen, id]) : [])));
  return new Map(regions.map((r) => [r.id, of(r.id, []).filter((c) => among.has(c))]));
}

const notes = (r: Row) => [r.paused && "Billing is paused there, and stays paused.", r.first_run && "A person starts the first run after the move."].filter(Boolean).join(" ");

/** The first few, and all of them on a press. */
function Clubs({ rows }: { rows: Row[] }) {
  const [all, setAll] = useState(rows.length <= FEW), long = all && rows.length > FEW, dated = rows.some((r) => r.first_at);
  return (
    <>
      <div className={long ? "scroll long" : "scroll"} role={long ? "region" : undefined} aria-label={long ? "All clubs that will change" : undefined} tabIndex={long ? 0 : undefined}>
        <table className="club-days" aria-label="Clubs that will change">
          <thead><tr><th scope="col">Club</th><th scope="col">Now</th><th scope="col">New</th>{dated && <th scope="col">First billing</th>}</tr></thead>
          <tbody>{(all ? rows : rows.slice(0, FEW)).map((r) => (
            <tr key={r.club_id}>
              <th scope="row">{r.club}{notes(r) && <small>{notes(r)}</small>}</th>
              <td data-name="Now">{by(r.before)}</td>
              <td data-name="New">{by(r.after)}</td>
              {dated && <td data-name="First billing">{r.first_at && momentIn(r.first_at, r.time_zone)}</td>}
            </tr>
          ))}</tbody>
        </table>
      </div>
      {!all && <button type="button" className="link" onClick={() => setAll(true)}>Show all {count(rows.length)}</button>}
    </>
  );
}

/** Who is left out for each reason. One that was ticked stays in the list, so that the tick can be taken back. */
function LeftOut({ rows, also, onAlso }: { rows: Schemas["ClubLeftOut"][]; also: string[]; onAlso: (why: string) => void }) {
  const [open, setOpen] = useState<string>();
  return (
    <ul className="left-out" aria-label="Left out">
      {Object.keys(why).filter((w) => also.includes(w) || rows.some((r) => r.why === w)).map((w) => {
        const its = rows.filter((r) => r.why === w);
        return (
          <li key={w}>
            <button type="button" aria-expanded={open === w} disabled={!its.length} onClick={() => setOpen(open === w ? undefined : w)}><Icon name="down" size={14} /><span>{why[w]}</span><b>{its.length ? `${count(its.length)} left out` : "None left out"}</b></button>
            {may.includes(w) && <Tick label="Change these as well" aria-label={`${why[w]}: change these as well`} checked={also.includes(w)} onChange={() => onAlso(w)} />}
            {open === w && its.length > 0 && <ul className="who-of open" aria-label={why[w]} tabIndex={0}>{its.map((r) => <li key={r.club_id}><b>{r.club}</b><span>{by(r.before)}</span></li>)}</ul>}
          </li>
        );
      })}
    </ul>
  );
}
