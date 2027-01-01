import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { Schemas } from "../../api";
import { date, every, local, many, money } from "../../format";
import { useKeptEach } from "../../kept";
import { Button, DateField, Dialog, Failed } from "../../ui";
import { call, dayAt, type Membership as Its, next, renew, say, useClubs, useMe, useMemberships, useVisit } from "./data";
import { both, Fact, Nothing, Part, Row, Waits } from "./parts";

type Ask = Schemas["ChangeAsk"];
type Options = Schemas["ChangeOptions"];
const sum = (m: Schemas["Money"]) => money(m.amount_minor, m.currency);
const words: Record<string, string> = { active: "Active", frozen: "Frozen", pending: "Not started yet", ended: "Ended" };

export function Membership() {
  const all = useMemberships(), clubs = useClubs(), visit = useVisit(), asked = both(all, clubs, visit), now = all.data?.filter((m) => m.state !== "ended") ?? [], old = all.data?.filter((m) => m.state === "ended") ?? [];
  return (
    <>
      <h1 tabIndex={-1}>Membership</h1>
      {asked.error ? <Failed error={asked.error} again={() => asked.refetch()} /> : asked.isPending || !visit.data ? <Waits rows={2} tall /> : !now.length ? <Nothing>You have no membership. To get one, please see the front desk.</Nothing> : now.map((m) => /* A club that has closed is not among the clubs any more. */ <One key={m.id} m={m} zone={clubs.data?.find((c) => c.id === m.club_id)?.time_zone ?? visit.data.club.time_zone} />)}
      {old.length > 0 && <Part title="Ended"><ul>{old.map((m) => <Row key={m.id} title={m.plan} text={`${date(m.starts_on)} to ${m.ends_on ? date(m.ends_on) : ""}, ${m.club}`} />)}</ul></Part>}
    </>
  );
}

function One({ m, zone }: { m: Its; zone: string }) {
  const me = useMe().data, visit = useVisit().data;
  const options = useQuery({ queryKey: ["my", "options", m.id], enabled: m.pays, queryFn: () => call<Options>(`/memberships/${m.id}/options`) });
  const [open, setOpen] = useState<"freeze" | "cancel">();
  const o = options.data, picture = visit?.pictures[""];
  return (
    <div className="m-cols m-membership">
      <div>
        <section className="m-pass">
          {picture && <img src={picture} alt="" />}
          <p>{m.club}</p><h2>{m.plan}</h2><p className="m-ends"><span>{me && `${me.first_name} ${me.last_name}`}</span><span>{words[m.state]}</span></p>
        </section>
        <dl>
          {m.price && <Fact name="Price">{sum(m.price)} {every[m.billing_cadence]}</Fact>}
          <Fact name="Covers">{m.covers.join(", ")}</Fact>
          <Fact name="Since">{date(m.starts_on)}</Fact>
          {m.commitment_ends_on && m.commitment_ends_on >= dayAt(new Date(), zone) && <Fact name="Runs at least until">{date(m.commitment_ends_on)}</Fact>}
          {m.freeze && <Fact name="Frozen">{date(m.freeze.starts_on)}{m.freeze.ends_on ? ` to ${date(m.freeze.ends_on)}` : ", with no end yet"}</Fact>}
          {m.ends_on && <Fact name="Last day">{date(m.ends_on)}</Fact>}
        </dl>
      </div>
      {m.pays && (
        <Part title="Change" asked={options}>
          <ul>
            {o?.freeze && <Row title="Freeze" text={o.freeze.fee ? `${sum(o.freeze.fee)}${o.freeze.fee_once ? "" : " a month"}` : "No fee"} onOpen={() => setOpen("freeze")} />}
            {o?.cancel && <Row title="End membership" text={`Last day would be ${date(o.cancel.first_last_day)}`} onOpen={() => setOpen("cancel")} />}
          </ul>
          {o?.note && <Nothing>{local(o.note)}</Nothing>}
          {o && !o.freeze && !o.cancel && !o.note && <Nothing>To change this membership, please see the front desk.</Nothing>}
        </Part>
      )}
      {open && o && <Change m={m} zone={zone} options={o} kind={open} onClose={() => setOpen(undefined)} />}
    </div>
  );
}

/** What it does and costs is said by the server for exactly these days, before the button that does it. */
function Change({ m, zone, options, kind, onClose }: { m: Its; zone: string; options: Options; kind: "freeze" | "cancel"; onClose: () => void }) {
  const client = useQueryClient(), f = options.freeze, c = options.cancel;
  const first = kind === "freeze" ? f!.first_day : c!.first_last_day;
  const usual = f ? Math.min(Math.max(30, f.least_days), f.most_days) : 0;
  const [from, setFrom] = useState<string | null>(first);
  const [until, setUntil] = useState<string | null>(kind === "freeze" ? next(first, usual - 1) : null);
  const ask: Ask | null = !from ? null : kind === "cancel" ? { kind: "cancel", last_day: from } : until ? { kind: "freeze", from, until } : null;
  const effect = useQuery({ queryKey: ["my", "effect", m.id, ask], enabled: Boolean(ask), retry: false, staleTime: 0, queryFn: () => call<Schemas["ChangeEffect"]>(`/memberships/${m.id}/changes/preview`, ask) });
  const each = useKeptEach(), [busy, setBusy] = useState(false), [error, setError] = useState<unknown>();
  // Other days are another change. The same days pressed twice are one.
  const save = async () => {
    setBusy(true);
    setError(undefined);
    try {
      await each(JSON.stringify(ask), (key) => call<Schemas["ChangeEffect"]>(`/memberships/${m.id}/changes`, ask, key));
      say(kind === "freeze" ? `Frozen from ${date(from!)}.` : `Your membership ends on ${date(from!)}.`);
      onClose();
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
      void renew(client);
    }
  };
  const shows = effect.data && !effect.isFetching, day = from && date(from), here = dayAt(new Date(), zone);
  return (
    <Dialog title={kind === "freeze" ? "Freeze membership" : "End membership"} onClose={onClose}>
      {kind === "freeze" ? (
        <>
          <div className="m-days">
            <DateField label="First day" from={here} value={from} min={f!.first_day} onChange={(d) => { setFrom(d); if (d && (!until || until < next(d, f!.least_days - 1) || until > next(d, f!.most_days - 1))) setUntil(next(d, usual - 1)); }} />
            <DateField label="Last day" from={here} value={until} min={from ? next(from, f!.least_days - 1) : undefined} max={from ? next(from, f!.most_days - 1) : undefined} onChange={setUntil} />
          </div>
          <p className="quiet">{f!.least_days === f!.most_days ? many(f!.least_days, "day") : `${f!.least_days} to ${many(f!.most_days, "day")}`}</p>
        </>
      ) : <><DateField label="Last day" from={here} value={from} min={c!.first_last_day} onChange={setFrom} /><p className="quiet m-note">{c!.notice_days > 0 ? `This membership needs ${c!.notice_days} days' notice.` : "No notice is needed."}</p></>}
      <section className="m-effect" aria-live="polite" aria-busy={effect.isFetching}>
        <h3>What changes</h3>
        {effect.error ? <p className="problem">{local(effect.error.message)}</p> : !ask ? <p className="quiet">Choose the days first.</p> : !shows ? <Waits rows={4} /> : <ul>{effect.data!.says.map((s) => <li key={s}>{local(s)}</li>)}</ul>}
      </section>
      {error !== undefined && <Failed error={error} />}
      <div className="m-foot"><Button onClick={onClose}>Keep as it is</Button><Button kind="main" busy={busy} disabled={!shows || Boolean(effect.error)} onClick={save}>{kind === "freeze" ? `Freeze from ${day ?? ""}` : `End on ${day ?? ""}`}</Button></div>
    </Dialog>
  );
}
