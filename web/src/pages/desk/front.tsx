import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { type KeyboardEvent as Press, useCallback, useDeferredValue, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import api, { ask, type Schemas } from "../../api";
import { useKeptInTurn } from "../../kept";
import { age, count, date, money, weekdayDate } from "../../format";
import { applyTheme, theme } from "../../theme";
import { Button, Failed, LinkButton, Loading, Logo, Menu, TextButton } from "../../ui";
import { clockThere, dayThere, pointsOf, todayThere, useChange, useOneClub, usePoints } from "./common";
import { DrawerDialog } from "./drawer";
import { GuestDialog, PersonNow } from "./person-now";
import { type Cart, Sell } from "./sell";
import "../desk.css";

type Answer = Schemas["ScanAnswer"];
const POINT = "harbor-desk-point";
/** Nobody's page stays open to the lobby for longer than this. */
const LEFT_ALONE = 120_000;

/** Full screen, for somebody with a line in front of them. A scan or a name can be typed at any moment, wherever the focus is. */
export function FrontDesk() {
  const { clubs, club, choose } = useOneClub();
  useEffect(() => { document.title = "Front desk · Harbor"; }, []);
  if (!clubs.length) return <div className="desk"><Loading rows={4} /></div>;
  if (!club) return (
    <div className="desk choosing">
      <h1 tabIndex={-1}>Which club is this desk in?</h1>
      <ul>{clubs.map((c) => <li key={c.id}><Button onClick={() => choose(c.id)}>{c.name}</Button></li>)}</ul>
      <Link className="link" to="/">Leave front desk</Link>
    </div>
  );
  return <Desk key={club.id} club={club} />;
}

function Desk({ club }: { club: Schemas["Club"] }) {
  const client = useQueryClient();
  const [kept, setKept] = useState(() => localStorage.getItem(POINT));
  const desks = (all?: Schemas["Point"][]) => (all ?? []).filter((p) => p.kind === "desk");
  const chosen = (of: Schemas["Point"][]) => of.find((p) => p.id === kept) ?? of[0];
  const points = desks(usePoints(club.id).data);
  const point = chosen(points);
  const [text, setText] = useState("");
  const [now, setNow] = useState<Answer>();
  const [cart, setCart] = useState<Cart>();
  const [open, setOpen] = useState<"guest" | "drawer">();
  const [dark, setDark] = useState(() => theme() === "dark" || (theme() === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches));
  const field = useRef<HTMLInputElement>(null);
  const typed = useDeferredValue(text.trim());

  const refresh = useCallback(() => { for (const k of ["entries", "guests"]) client.invalidateQueries({ queryKey: [k] }); }, [client]);
  const clear = useCallback(() => { setText(""); setNow(undefined); field.current?.focus(); }, []);
  const add = (item: Schemas["Shelf"]) => setCart((c) => {
    const had = c?.lines.find((l) => l.item.id === item.id);
    const lines = c?.lines ?? [];
    return { person: c?.person, lines: had ? lines.map((l) => (l === had ? { ...l, quantity: l.quantity + 1 } : l)) : [...lines, { item, quantity: 1 }] };
  });

  const [lost, setLost] = useState<Error>();
  // Things are scanned faster than they are answered. Each waits for the one before, and none is lost.
  const scan = useKeptInTurn(
    async (value: string, key) => {
      // A card can be read before the desks are known. The visit needs its desk, and without an answer the person still comes in.
      const its = point ?? chosen(desks(await client.ensureQueryData(pointsOf(club.id)).catch(() => undefined)));
      return ask(api.POST("/v1/desk/scan", { headers: key, body: { club_id: club.id, point_id: its?.id, text: value } }));
    },
    (answer, value) => {
      if (answer.kind === "item" && answer.item) { add(answer.item); return; }
      setNow(answer);
      // A card nobody knows stays in the field, so it can be read and put right.
      if (answer.kind !== "unknown") { setCart(undefined); refresh(); } else setText((t) => t || value);
    },
    (e, value) => { setLost(e); setText((t) => t || value); },
  );
  const send = (value: string) => { scan(value); setLost(undefined); setText(""); };
  const look = useChange((id: string) => ask(api.GET("/v1/desk/people/{id}", { params: { path: { id }, query: { club_id: club.id } } })), {
    done: (card) => { setText(""); setCart(undefined); setNow({ kind: "person", card, again: false }); },
  });
  const read = (id: string) => look.go(id);

  const found = useQuery({
    queryKey: ["desk-find", club.id, typed], enabled: typed.length > 1, placeholderData: keepPreviousData,
    queryFn: () => ask(api.GET("/v1/desk/find", { params: { query: { club_id: club.id, text: typed } } })),
  });
  // What was found for the letters before is shown, but Enter never opens it.
  const ready = Boolean(found.data) && !found.isPlaceholderData && typed === text.trim();
  const results = typed.length > 1 && found.data ? [
    ...found.data.people.map((p, _, all) => ({ id: p.person_id, name: p.name, note: [p.birth_date && (age(p.birth_date) < 18 ? `${age(p.birth_date)} years old` : all.some((o) => o !== p && o.name === p.name) && `Born ${date(p.birth_date)}`), p.plan ?? "No membership", p.home_club].filter(Boolean).join(", "), do: () => read(p.person_id) })),
    ...found.data.guests.map((g) => ({ id: g.id, name: g.name, note: g.host ? `Guest of ${g.host}` : "Guest", do: () => { setText(""); setNow({ kind: "guest", guest: g, again: false }); } })),
    ...found.data.items.map((i) => ({ id: i.id, name: i.name, note: money(i.price_minor, i.currency), do: () => { add(i); setText(""); } })),
  ] : [];
  const [at, setAt] = useState(0);
  const [eager, setEager] = useState("");
  useEffect(() => { setAt(0); }, [typed]);
  const hand = Math.min(at, results.length - 1);
  // A name has no digits, and every card, code and barcode has some.
  const isName = !/\d/.test(text);
  const press = (e: Press) => {
    const to = { ArrowDown: Math.min(hand + 1, results.length - 1), ArrowUp: Math.max(hand - 1, 0) }[e.key];
    if (to !== undefined) { e.preventDefault(); setAt(to); return; }
    if (e.key !== "Enter" || !text.trim()) return;
    e.preventDefault();
    if (!isName && at === 0) { send(text.trim()); } else if (ready) results[hand]?.do(); else setEager(text.trim());
  };
  // Enter was pressed before the answer came.
  useEffect(() => {
    if (!eager) return;
    if (eager !== text.trim()) setEager("");
    else if (ready) { setEager(""); results[0]?.do(); }
  });

  // Whatever has the focus, typing goes to the field: a scanner is a keyboard that types very fast.
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      const over = document.querySelector("dialog[open], [popover]:popover-open"), from = e.target as HTMLElement;
      if (over || e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.key === "F2") { e.preventDefault(); setCart((c) => (c ? undefined : { lines: [] })); return; }
      if (e.key === "Escape" && !e.defaultPrevented) { clear(); return; }
      if (e.key.length === 1 && e.key !== " " && !from.closest("input, textarea, select")) field.current?.focus();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [clear]);
  useEffect(() => {
    if (!now) return;
    const t = setTimeout(() => { if (!document.querySelector("dialog[open]")) setNow(undefined); }, LEFT_ALONE);
    return () => clearTimeout(t);
  }, [now]);

  const error = lost ?? look.error;
  return (
    <div className="desk">
      <header className="desk-bar">
        <Link to="/" aria-label="Harbor, today"><Logo /></Link>
        <h1 className="hidden" tabIndex={-1}>Front desk</h1>
        {points.length > 1
          ? <Menu label={`Desk: ${point?.name}. Change`} words={`${club.name}, ${point?.name}`} look="quiet" end={false} items={points.map((p) => ({ name: p.name, on: p === point, do: () => { localStorage.setItem(POINT, p.id); setKept(p.id); } }))} />
          : <span className="quiet">{club.name}</span>}
        <Clock zone={club.time_zone} />
        <Menu words="More" items={[
          { name: "Cash drawer", do: () => setOpen("drawer") }, { name: "Sales and returns", to: "/sales" },
          { name: dark ? "Light screen" : "Dark screen", line: true, do: () => { applyTheme(dark ? "light" : "dark"); setDark(!dark); } },
          { name: "Leave front desk", to: "/", line: true },
        ]} />
      </header>
      <div className="desk-find" role="search">
        <input
          ref={field} autoFocus type="search" role="combobox" aria-label="Scan a card or type a name" placeholder="Scan a card or type a name" autoComplete="off" spellCheck={false}
          aria-expanded={results.length > 0} aria-controls="found" aria-activedescendant={results.length ? `found-${hand}` : undefined} value={text}
          onChange={(e) => { setText(e.target.value); setLost(undefined); look.clear(); }} onKeyDown={press}
        />
        <Button onClick={() => setCart(cart ? undefined : { lines: [] })} aria-pressed={Boolean(cart)}>Sell</Button>
        <Button onClick={() => setOpen("guest")}>Add a guest</Button>
      </div>
      <div className="desk-body">
        <div className="desk-now" aria-live="polite">
          {error && <Failed error={error} />}
          {typed.length > 1 ? (
            <ul id="found" role="listbox" aria-label="Found" className="found">
              {results.map((r, n) => <li key={r.id} id={`found-${n}`} role="option" aria-selected={n === hand} onMouseMove={() => setAt(n)} onClick={r.do}><strong>{r.name}</strong><span className="quiet">{r.note}</span></li>)}
              {now?.kind === "unknown" && ready && !results.length ? <li className="none"><strong>{now.words ?? "Nobody has this card."}</strong><span className="quiet">Type a name to give it to somebody.</span></li>
                : ready && !results.length && <li className="none quiet">{isName ? "Nobody matches." : "Press Enter to read it as a card."}</li>}
            </ul>
          ) : cart ? <Sell club={club} point={point?.id} cart={cart} onChange={setCart} onAdd={add} onClose={() => { setCart(undefined); field.current?.focus(); }} onDrawer={() => setOpen("drawer")} />
            : now && now.kind !== "unknown" ? <PersonNow answer={now} club={club} point={point?.id} onRead={read} onSell={(person) => setCart({ person, lines: [] })} onDone={(answer) => { setNow(answer); refresh(); field.current?.focus(); }} onClear={clear} />
              : <Waiting club={club.id} onGuest={(guest) => setNow({ kind: "guest", guest, again: false })} />}
        </div>
        <Recent club={club} onRead={read} />
      </div>
      {open === "guest" && <GuestDialog club={club} host={now?.card ? { id: now.card.person_id, name: `${now.card.first_name} ${now.card.last_name}` } : null} onClose={() => setOpen(undefined)} onDone={(guest) => { setOpen(undefined); refresh(); setNow({ kind: "guest", guest, again: false }); }} />}
      {open === "drawer" && <DrawerDialog club={club} point={point} onClose={() => setOpen(undefined)} />}
    </div>
  );
}

function Clock({ zone }: { zone: string }) {
  const [now, setNow] = useState(() => new Date().toISOString());
  useEffect(() => { const t = setInterval(() => setNow(new Date().toISOString()), 5_000); return () => clearInterval(t); }, []);
  return <time className="desk-clock">{clockThere(now, zone)}</time>;
}

/** Between two people: who is expected. */
function Waiting({ club, onGuest }: { club: string; onGuest: (g: Schemas["Guest"]) => void }) {
  const guests = useQuery({ queryKey: ["guests", club], queryFn: () => ask(api.GET("/v1/desk/guests", { params: { query: { club_id: club } } })) });
  const expected = guests.data?.filter((g) => !g.used_at && !g.cancelled_at) ?? [];
  return (
    <div className="desk-wait">
      <p className="desk-ready">Ready to scan</p>
      {expected.length > 0 && (
        <section className="section"><header><h2>Guests expected today</h2></header>
          <ul className="lines">{expected.map((g) => <li key={g.id}><span><strong>{g.name}</strong>{g.host && <small>Guest of {g.host}</small>}</span><Button small onClick={() => onGuest(g)}>Check in</Button></li>)}</ul>
        </section>
      )}
    </div>
  );
}

function Recent({ club, onRead }: { club: Schemas["Club"]; onRead: (id: string) => void }) {
  const entries = useQuery({ queryKey: ["entries", "desk", club.id], refetchInterval: 15_000, queryFn: () => ask(api.GET("/v1/desk/entries", { params: { query: { club_id: club.id, limit: 12 } } })) });
  const undo = useChange((id: string, key) => ask(api.POST("/v1/desk/entries/{id}/undo", { params: { path: { id } }, headers: key })), { fresh: ["entries", "guests"] });
  const dayOf = (e?: Schemas["EntryRow"]) => (e ? dayThere(e.happened_at, club.time_zone) : todayThere(club.time_zone));
  const fresh = (e: Schemas["EntryRow"]) => !e.undone && !e.offline && Date.now() - new Date(e.happened_at).getTime() < 9 * 60_000;
  return (
    <aside className="desk-recent" aria-label="Latest">
      <header><h2>Latest</h2>{entries.data?.in_today != null && <span className="quiet">{entries.data.in_today ? `${count(entries.data.in_today)} in today` : "Nobody in today"}</span>}</header>
      {entries.error && <Failed error={entries.error} again={() => entries.refetch()} />}
      {undo.error && <Failed error={undo.error} />}
      <ul>
        {entries.data?.entries.flatMap((e, n, all) => [
          // Rows of another day stand under that day.
          dayOf(e) !== dayOf(all[n - 1]) && <li key={dayOf(e)} className="of-day">{weekdayDate(dayOf(e))}</li>,
          <li key={e.id}>
            <time>{clockThere(e.happened_at, club.time_zone)}</time>
            <div>
              {e.person_id ? <button type="button" onClick={() => onRead(e.person_id!)}>{e.name}</button> : <strong>{e.name ?? "Unknown card"}</strong>}
              {e.undone ? <small>Taken back</small> : !e.let_in ? <small className="problem">Not let in</small> : e.overruled ? <small>Let in: {e.note}</small> : e.how === "guest" && <small>Guest</small>}
            </div>
            {fresh(e) && <TextButton aria-label={`Undo ${e.name ?? "this entry"}`} disabled={undo.busy} onClick={() => undo.go(e.id)}>Undo</TextButton>}
          </li>,
        ])}
      </ul>
      {entries.data && entries.data.entries.length > 0 && <LinkButton small to="/entries">See all</LinkButton>}
    </aside>
  );
}
