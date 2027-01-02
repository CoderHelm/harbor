import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useState } from "react";
import { Link } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { useGoAfter, useKept, useOpen } from "../../kept";
import { useClub, useToday } from "../../club";
import { date, local, many } from "../../format";
import { Area, Button, Choose, DateField, Dialog, Effect, Failed, Field, Loading, toast } from "../../ui";
import { currencyOf, type Item, type Kind, type Money, newOne, shown, useAddress, type Values } from "./data";
import { Fields } from "./fields";
import { act, sent } from "./saving";

const Trouble = ({ error }: { error: unknown }) => (error ? <p className="wrong" role="alert">{error instanceof Failure ? error.message : "Something went wrong. Try again."}</p> : null);

/** Asks for the few things a new record cannot be without, and opens it. The rest is written there. */
export function New({ kind, start = {}, goesWith, onClose, onMade }: { kind: Kind; start?: Values; goesWith?: string; onClose: () => void; onMade?: (item: Item) => void }) {
  const go = useGoAfter(), open = useOpen(), address = useAddress(), client = useQueryClient();
  const { clubs } = useClub();
  const [values, setValues] = useState<Values>({ ...Object.fromEntries(kind.fields.filter((f) => f.start != null).map((f) => [f.name, f.start])), ...start });
  const [tried, setTried] = useState(false);
  const plain = ["text", "money", "number", "percent", "link", "choice"];
  const asked = kind.fields.filter((f) => (f.name === kind.title_from || (f.required && plain.includes(f.type) && f.start == null)) && !(f.name in start)).slice(0, 4);
  const currency = currencyOf(clubs, values.clubs), where = kind.fields.find((f) => f.type === "clubs"), sum = asked.findIndex((f) => f.type === "money");
  // An amount says nothing before its currency is known.
  const fields = where && sum >= 0 && !(where.name in start) && !currencyOf(clubs, undefined) ? asked.toSpliced(sum, 0, where) : asked;
  const put = (f: string, v: unknown) => setValues((old) => {
    const next = { ...old }; if (v === undefined || v === "") delete next[f]; else next[f] = v;
    const own = f === where?.name ? currencyOf(clubs, v) : undefined;
    if (own) for (const { name } of asked.filter((x) => x.type === "money")) if (next[name]) next[name] = { ...(next[name] as Money), currency: own };
    return next;
  });
  const missing = (f: string) => (tried && values[f] === undefined ? "This is needed." : undefined);
  const make = useKept(
    (_: void, key) => ask(api.POST("/v1/content", { headers: key, body: { kind: kind.code, values: sent(values), goes_with: goesWith } })),
    (item) => {
      void client.invalidateQueries({ queryKey: ["content"] });
      const here = open();
      if (onMade) onMade(item); else go(address(kind.code, item.id), `${item.title} is added as a draft.`);
      if (here) onClose();
    },
  );
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTried(true);
    if (!asked.some((f) => shown(f, values) && values[f.name] === undefined)) make.mutate();
  };
  return (
    <Dialog title={newOne(kind)} onClose={onClose}>
      <form onSubmit={submit}>
        <Fields fields={fields.map((f) => ({ ...f, help: f.help?.startsWith("Leave") ? null : f.help }))} values={values} currency={currency} epoch={0} wrong={missing} set={put} />
        <Trouble error={make.error} />
        <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" type="submit" busy={make.isPending}>Start a draft</Button></footer>
      </form>
    </Dialog>
  );
}

/** A short message to go with a request or a refusal. */
export function Note({ title, label, hint, button, needed, run, onClose, children }: { title: string; label: string; hint?: string; button: string; needed?: string; run: (note?: string) => Promise<unknown>; onClose: () => void; children?: ReactNode }) {
  const [note, setNote] = useState("");
  const [error, setError] = useState<string>();
  const send = useMutation({ mutationFn: () => run(note.trim() || undefined), onSuccess: onClose });
  return (
    <Dialog title={title} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (needed && !note.trim()) setError(needed); else send.mutate(); }}>
        {children}
        <Area label={label} hint={hint} optional={!needed} error={error} maxLength={1000} value={note} onChange={(e) => { setNote(e.target.value); setError(undefined); }} />
        <Trouble error={send.error} />
        <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" type="submit" busy={send.isPending}>{button}</Button></footer>
      </form>
    </Dialog>
  );
}

/** What the check found, each with the way to the record it is about. */
export function Found({ found, here, onClose }: { found: Schemas["ContentFound"][]; here?: string; onClose?: () => void }) {
  const address = useAddress();
  return (
    <ul className="findings">
      {found.map((f, n) => (
        <li key={n}>
          {f.id !== here && <Link className="link" to={`${address(f.kind, f.id)}${f.field ? `#${f.field}` : ""}`} onClick={onClose}>{f.title}</Link>}
          <span className={f.stops ? "problem" : undefined}>{local(f.message)}</span>
        </li>
      ))}
    </ul>
  );
}

export const keeps = (n: number) => (n === 1 ? "1 membership keeps what it was sold." : `${many(n, "membership")} keep what they were sold.`);

const useCheck = (item: Item, day?: string, enabled = true) => useQuery({
  queryKey: ["content", "check", item.id, item.draft?.version, day], enabled, staleTime: 0,
  queryFn: () => ask(api.POST("/v1/content/{id}/check", { params: { path: { id: item.id } }, body: { starts_on: day } })),
});

/** Who a rule is for, in numbers, for whoever asks for a review and whoever gives it. */
export function Counted({ item }: { item: Item }) {
  const check = useCheck(item);
  if (check.error) return <Failed error={check.error} again={() => check.refetch()} />;
  if (!check.data) return <Loading rows={1} label="Counting" />;
  return check.data.counted.length > 0 && <ul>{check.data.counted.map((text) => <li key={text}>{text}</li>)}</ul>;
}

/** Now or on a day, with what the check finds and what changes for members, before it is done. */
export function Publish({ item, onClose, onDone }: { item: Item; onClose: () => void; onDone: (item: Item) => void }) {
  const [later, setLater] = useState(false);
  const [on, setOn] = useState<string | null>(null);
  const now = useToday();
  const day = later ? on ?? undefined : undefined;
  const check = useCheck(item, day, !later || Boolean(on));
  const go = useMutation({ mutationFn: () => act.publish(item.id, item.draft!.version, day), onSuccess: (done) => { onDone(done); onClose(); } });
  const c = check.data, away = item.draft?.retires;
  const ready = Boolean(c?.ready) && !check.isFetching && (!later || on);
  return (
    <Dialog title={away ? `Stop offering ${item.title}` : `Publish ${item.title}`} onClose={onClose}>
      <form onSubmit={(e) => { e.preventDefault(); if (ready) go.mutate(); }}>
        <fieldset className="when">
          <legend>When</legend>
          <label className="tick"><input type="radio" name="when" checked={!later} onChange={() => setLater(false)} data-first />Now</label>
          <label className="tick"><input type="radio" name="when" checked={later} onChange={() => setLater(true)} />From a day</label>
          {later && <DateField label="First day" value={on} min={now} onChange={setOn} hint="It starts at midnight at each club." />}
        </fieldset>
        {check.error ? <Failed error={check.error} again={() => check.refetch()} /> : later && !on ? null : !c ? <Loading rows={1} label="Checking" /> : (
          <Effect title={c.ready ? "What changes" : "Put right first"}>
            {c.found.length > 0 && <Found found={c.found} here={item.id} onClose={onClose} />}
            {c.ready && <p>{away ? "Nobody can buy or see it" : "It counts"} from {later || c.starts_on > now ? date(c.starts_on) : "now"}.{c.memberships > 0 && ` ${keeps(c.memberships)}`}</p>}
            {c.counted.length > 0 && <ul>{c.counted.map((text) => <li key={text}>{text}</li>)}</ul>}
          </Effect>
        )}
        <Trouble error={go.error} />
        <footer><Button onClick={onClose}>Cancel</Button><Button kind="blue" type="submit" busy={go.isPending} disabled={!ready}>{away ? "Stop offering it" : later ? "Set the day" : "Publish"}</Button></footer>
      </form>
    </Dialog>
  );
}

/** Puts a draft in a release that is there, or starts one with it. */
export function IntoRelease({ item, onClose, onDone }: { item: Item; onClose: () => void; onDone: () => void }) {
  const q = useQuery({ queryKey: ["content", "releases"], queryFn: () => ask(api.GET("/v1/content/releases")) });
  const open = (q.data ?? []).filter((r) => !r.published_at);
  const [chosen, setChosen] = useState<string>();
  const to = chosen ?? open[0]?.id ?? "new";
  const [name, setName] = useState("");
  const put = useKept(
    async (_: void, key): Promise<unknown> => {
      const r = open.find((x) => x.id === to);
      return r
        ? ask(api.PATCH("/v1/content/releases/{id}", { params: { path: { id: r.id }, header: { "If-Match": `"${r.version}"` } }, body: { add: [item.id] } }))
        : ask(api.POST("/v1/content/releases", { headers: key, body: { name, add: [item.id] } }));
    },
    () => { toast(`${item.title} is in the release.`); onDone(); onClose(); },
  );
  return (
    <Dialog title="Put in a release" onClose={onClose}>
      {!q.data ? q.error ? <Failed error={q.error} again={() => q.refetch()} /> : <Loading rows={1} /> : (
        <form onSubmit={(e) => { e.preventDefault(); put.mutate(); }}>
          <Choose label="Release" hint="Everything in a release goes out at the same moment." value={to} onChange={(e) => setChosen(e.target.value)}>
            {open.map((r) => <option key={r.id} value={r.id}>{r.name}{r.starts_on ? `, ${date(r.starts_on)}` : ""}</option>)}
            <option value="new">A new release</option>
          </Choose>
          {to === "new" && <Field label="Name" placeholder="Such as Spring prices" required value={name} maxLength={120} onChange={(e) => setName(e.target.value)} />}
          <Trouble error={put.error} />
          <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" type="submit" busy={put.isPending}>Put it in</Button></footer>
        </form>
      )}
    </Dialog>
  );
}

export function Sure({ title, button, run, onClose, children }: { title: string; button: string; run: () => Promise<unknown>; onClose: () => void; children: ReactNode }) {
  const go = useMutation({ mutationFn: run, onSuccess: onClose });
  return (
    <Dialog title={title} onClose={onClose}>
      <p>{children}</p>
      <Trouble error={go.error} />
      <footer><Button onClick={onClose}>Cancel</Button><Button kind="main" busy={go.isPending} onClick={() => go.mutate()}>{button}</Button></footer>
    </Dialog>
  );
}
