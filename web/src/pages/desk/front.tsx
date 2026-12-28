import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { type KeyboardEvent as Press, useCallback, useDeferredValue, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import { Link } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { useGone, useKept, useKeptInTurn } from "../../kept";
import { areasFor } from "../../areas";
import { count, many } from "../../format";
import { useMay, useSession } from "../../session";
import { applyTheme, theme } from "../../theme";
import { Button, Dialog, Failed, Icon, IconButton, Loading, Menu, toast } from "../../ui";
import { hasCamera, ScanWithCamera } from "./camera";
import { ChangeNow } from "./change";
import { NextClasses } from "./classes";
import { clockThere, pointsOf, useOneClub, usePoints } from "./common";
import { DrawerDialog } from "./drawer";
import { Found, guestHit, type Hit, itemHit, personHit } from "./found";
import { EndFreeze, FreezeNow } from "./freeze";
import { useDeskKeys } from "./keys";
import { useSample } from "./sample";
import { Line, useFloor } from "./line";
import { JoinNow, NewMember } from "./new-member";
import { type Answer, GuestDialog, type Panel, PersonNow } from "./person-now";
import { TakePhoto } from "./photo";
import { ReturnFrom } from "./return";
import { type Line as Taken, oneMore, Sell } from "./sell";
import { NotLetIn } from "./last-entries";
import { shortWhy } from "./why";
import { DESK_WINDOW } from "./window";
import { AllWorks, NotWorking } from "./working";
import "../desk.css";

type Club = Schemas["Club"];
const POINT = "harbor-desk-point";
const phone = window.matchMedia("(max-width: 820px)"), turns = (tell: () => void) => { phone.addEventListener("change", tell); return () => phone.removeEventListener("change", tell); };
/** Nobody's page stays open to the lobby for longer than this. */
const LEFT_ALONE = 120_000;
/** Whom an answer is about. One that comes late may not put somebody back who has left the desk. */
const whoIs = (of: Answer) => of.card?.person_id ?? of.guest?.id;
const dialogOpen = () => document.querySelector("dialog[open]") !== null;

/** Full screen, for somebody with a line in front of them. A scan or a name can be typed at any moment, wherever the focus is. */
export function FrontDesk() {
  const { clubs, club, choose } = useOneClub();
  useEffect(() => { document.title = "Front desk · Harbor"; }, []);
  if (!clubs.length) return <div className="desk"><Loading rows={4} /></div>;
  if (!club) return <WhichClub clubs={clubs} onChoose={choose} />;
  return <Desk key={club.id} club={club} onLeave={clubs.length > 1 ? () => choose("") : undefined} />;
}

/** Where leaving the desk goes. Whoever begins the day here would come straight back from the first page. */
function useAway() {
  const session = useSession().data;
  return areasFor(session).flatMap((a) => a.pages).find((p) => p.to !== "/desk")?.to ?? "/account";
}

/** Asked once on a computer, which then keeps it. */
function WhichClub({ clubs, onChoose }: { clubs: Club[]; onChoose: (id: string) => void }) {
  const [text, setText] = useState(""), away = useAway();
  const [hand, setHand] = useState(0);
  const wanted = text.trim().toLowerCase(), all = clubs.filter((c) => c.name.toLowerCase().includes(wanted));
  const hits: Hit[] = all.slice(0, 10).map((c) => ({ id: c.id, do: () => onChoose(c.id), row: <strong>{c.name}</strong> }));
  return (
    <div className="desk choosing">
      <h1 tabIndex={-1}>Which club is this desk at?</h1>
      <input
        type="search" role="combobox" autoFocus aria-label="Club" aria-expanded aria-controls="found" aria-activedescendant={hits.length ? `found-${hand}` : undefined} placeholder="Name of the club" autoComplete="off" spellCheck={false} value={text}
        onChange={(e) => { setText(e.target.value); setHand(0); }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") { e.preventDefault(); setHand(Math.min(hand + 1, hits.length - 1)); }
          if (e.key === "ArrowUp") { e.preventDefault(); setHand(Math.max(hand - 1, 0)); }
          if (e.key === "Enter") hits[hand]?.do();
        }}
      />
      <Found hits={hits} hand={hand} onHand={setHand} none="No club by that name." />
      {all.length > hits.length && <p className="quiet">{count(all.length - hits.length)} more. Type a few letters.</p>}
      <Link className="link" to={away}>Leave the front desk</Link>
    </div>
  );
}

function Desk({ club, onLeave }: { club: Club; onLeave?: () => void }) {
  const client = useQueryClient();
  const [kept, setKept] = useState(() => localStorage.getItem(POINT));
  const desks = (all?: Schemas["Point"][]) => (all ?? []).filter((p) => p.kind === "desk");
  const chosen = (of: Schemas["Point"][]) => of.find((p) => p.id === kept) ?? of[0];
  const points = desks(usePoints(club.id).data), gone = useGone();
  const point = chosen(points), small = useSyncExternalStore(turns, () => phone.matches);
  // On a phone the bar has no room for the name of the desk, so the choice stands under More.
  const choices = points.map((p) => ({ name: p.name, on: p === point, do: () => { localStorage.setItem(POINT, p.id); setKept(p.id); } }));
  // A card can be read before the desks are known. The visit needs its desk, and without an answer the person still comes in.
  const atDesk = async () => (point ?? chosen(desks(await Promise.race([client.ensureQueryData(pointsOf(club.id)).catch(() => undefined), gone]))))?.id;
  const [text, setText] = useState("");
  const [now, setNow] = useState<Answer>();
  /** Whose card is on its way. Nobody else's stands there meanwhile, so no key reaches the wrong person. */
  const [opening, setOpening] = useState<string>();
  const [error, setError] = useState<unknown>();
  /** A card that was scanned and is nobody's yet. It stays in hand until somebody else is scanned. */
  const [stray, setStray] = useState<string>();
  /** What was scanned last and is nobody's. When the same comes once more, it was read whole. */
  const unread = useRef<string>(undefined);
  const [adding, setAdding] = useState(false);
  const [panel, setPanel] = useState<Panel | "drawer">();
  const [basket, setBasket] = useState<Taken[]>([]);
  const [selling, setSelling] = useState(false);
  const [looking, setLooking] = useState(false);
  /** What was asked for while a sale is open. It waits until somebody says that the sale may go. */
  const [leaving, setLeaving] = useState<{ then: () => void }>();
  const sale = useRef(false);
  sale.current = basket.length > 0;
  const [dark, setDark] = useState(() => theme() === "dark" || (theme() === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches));
  const adds = useMay("people.write"), away = useAway();
  const field = useRef<HTMLInputElement>(null), turn = useRef(0);
  /** Whoever was asked for and whose card is still on its way. */
  const coming = useRef<string>(undefined);
  const typed = useDeferredValue(text.trim());
  const card = now?.card, person = card?.person_id;

  const refresh = useCallback(() => { for (const k of ["floor", "entries", "guests", "list"]) client.invalidateQueries({ queryKey: [k] }); }, [client]);
  /** Puts somebody else at the desk, or nobody. The basket belongs to one person and is never handed on. */
  const show = useCallback((answer?: Answer, keep = false, typing = false) => {
    turn.current++;
    coming.current = undefined;
    setNow(answer); setOpening(undefined); setError(undefined); if (!typing) setText(""); setAdding(false); setPanel(undefined); setLeaving(undefined);
    if (!keep) { setBasket([]); setSelling(false); }
    if (!answer) field.current?.focus();
  }, []);
  const clear = useCallback(() => { show(); setStray(undefined); }, [show]);
  /** Nothing that is not paid is put away without asking. */
  const safely = useCallback((then: () => void) => { if (sale.current) setLeaving({ then }); else then(); }, []);
  const read = useCallback(async (id: string, name = "", came?: Schemas["CameIn"]) => {
    const same = person === id, mine = same ? turn.current : (show(undefined, !person), ++turn.current);
    if (!same) { coming.current = id; setOpening(name || "Opening"); }
    try {
      const fresh = await ask(api.GET("/v1/desk/people/{id}", { params: { path: { id }, query: { club_id: club.id } } }));
      if (mine !== turn.current) return;
      setOpening(undefined);
      // A refusal is settled by what is read now. That somebody came in stays said.
      setNow((was) => (same && was?.entry?.let_in ? { ...was, card: fresh } : { kind: "person", card: fresh, again: false, entry: came && { id: came.entry_id, happened_at: came.happened_at, let_in: true, overruled: Boolean(came.note), note: came.note } }));
    } catch (e) {
      if (mine === turn.current) { coming.current = undefined; setOpening(undefined); setError(e); }
    }
    refresh();
  }, [club.id, person, refresh, show]);

  // Who waits is seen to by one desk at a time.
  const floor = useFloor(club.id), row = floor.data?.waiting.find((w) => w.person_id === person);
  const elsewhere = row?.taken_by && !row.mine ? row.taken_by : undefined;
  const free = row !== undefined && !row.taken_by;
  /** Everybody this desk has taken. Whoever does not stand here any more is left, also when the answer to taking them came late. */
  const holds = useRef(new Set<string>()), here = useRef<string>(undefined);
  here.current = person;
  const leave = useCallback((id: string) => { holds.current.delete(id); ask(api.POST("/v1/desk/waiting/leave", { keepalive: true, body: { club_id: club.id, person_id: id, desk_id: DESK_WINDOW } })).then(refresh, () => { holds.current.add(id); }); }, [club.id, refresh]);
  const take = useCallback((id: string, over: boolean) => ask(api.POST("/v1/desk/waiting/take", { body: { club_id: club.id, person_id: id, over, desk_id: DESK_WINDOW } }))
    .then(() => { holds.current.add(id); if (here.current !== id && coming.current !== id) leave(id); else refresh(); }, (e) => { if (e instanceof Failure && e.status === 409) refresh(); }), [club.id, leave, refresh]);
  const heard = floor.dataUpdatedAt;
  useEffect(() => { if (person && free) take(person, false); }, [person, free, heard, take]);
  // Nobody stays with a desk that was closed, or that was loaded again while it took them.
  useEffect(() => {
    const all = () => { for (const id of [...holds.current]) leave(id); };
    window.addEventListener("pagehide", all);
    return () => { window.removeEventListener("pagehide", all); all(); };
  }, [leave]);
  const next = useKept(
    (leaving: string | undefined, key) => ask(api.POST("/v1/desk/waiting/take", { headers: key, body: { club_id: club.id, leaving, over: false, desk_id: DESK_WINDOW } })),
    ({ person: w }, leaving) => { if (leaving) holds.current.delete(leaving); if (w) holds.current.add(w.person_id); if (w) read(w.person_id, w.name); else { clear(); refresh(); } },
    setError,
  );
  // Answers come late, in another order or not at all. So what Harbor says is looked at each time, and whoever is with this window and does not stand here is left until that is done.
  const calling = next.isPending;
  useEffect(() => {
    if (person === coming.current) coming.current = undefined;
    // The next one is with this window before it knows who that is.
    if (calling) return;
    for (const w of floor.data?.waiting ?? []) if (w.mine) holds.current.add(w.person_id);
    for (const id of [...holds.current]) if (id !== person && id !== coming.current) leave(id);
  }, [person, opening, calling, floor.data, heard, leave]);
  const goNext = () => { if (!next.isPending) safely(() => next.mutate(person)); };
  // What was rung up before anybody stood there goes with whoever comes. Otherwise a sale is somebody's.
  const go = (id: string, name?: string, came?: Schemas["CameIn"]) => {
    if (now && person !== id) safely(() => { read(id, name, came); }); else read(id, name, came);
  };

  const guest = (g: Schemas["Guest"]) => {
    const it: Answer = { kind: "guest", guest: g, again: false };
    if (now) safely(() => show(it)); else show(it, true);
  };

  const add = (item: Schemas["Shelf"]) => { setBasket((b) => oneMore(b, item)); setSelling(true); };
  // Things are scanned faster than they are answered. Each waits for the one before, and none is lost, also when the page is closed or loaded again.
  const scan = useKeptInTurn(async ({ value, hand }: { value: string; hand?: boolean }, key) => ask(api.POST("/v1/desk/scan", { headers: key, keepalive: true, body: { club_id: club.id, point_id: await atDesk(), text: value, again: unread.current === value, by_hand: hand } })), (answer, { value }) => {
    refresh();
    const cut = answer.entry?.reason === "not_read";
    unread.current = answer.kind === "unknown" ? value : undefined;
    const a = answer.card, who = a ? `${a.first_name} ${a.last_name}` : answer.guest?.name;
    // What is being filled in stays. The scan is still done, and is said.
    const others = sale.current && now !== undefined && a?.person_id !== person;
    if (dialogOpen() || adding || panel === "join" || (others && !answer.item)) {
      toast(answer.item ? `${answer.item.name} was not added. Finish this first.` : !who ? answer.words ?? "Nothing matches that code." : answer.entry?.let_in ? `${who} is checked in.` : `${who}: ${a ? shortWhy(a.decision.reason).toLowerCase() : "expected guest"}.`);
    } else if (answer.item) add(answer.item);
    // Whatever was typed since is a name or the next scan, and keeps its letters.
    else { show(answer, true, true); setStray(!cut && answer.kind === "unknown" ? value : undefined); if (cut) field.current?.focus(); else if (answer.kind === "unknown") setText((t) => t || value); }
  }, (e, { value }) => { setError(e); setText((t) => t || value); });
  const send = (value: string, hand?: boolean) => { scan({ value, hand }); setText(""); setError(undefined); };
  const sample = useSample(club.id, send, setError);

  const found = useQuery({
    queryKey: ["desk-find", club.id, typed], enabled: typed.length > 1, placeholderData: keepPreviousData,
    queryFn: () => ask(api.GET("/v1/desk/find", { params: { query: { club_id: club.id, text: typed } } })),
  });
  // What was found for the letters before is shown, but Enter never opens it.
  const ready = Boolean(found.data) && !found.isPlaceholderData && typed === text.trim();
  const hits: Hit[] = typed.length > 1 && found.data ? [
    ...found.data.people.map((p) => personHit(p, typed, () => go(p.person_id, p.name))),
    ...found.data.guests.map((g) => guestHit(g, () => guest(g))),
    ...found.data.items.map((i) => itemHit(i, () => { add(i); setText(""); })),
  ] : [];
  const [at, setAt] = useState(0);
  const [eager, setEager] = useState("");
  useEffect(() => { setAt(0); }, [typed]);
  const hand = Math.max(0, Math.min(at, hits.length - 1));
  // A name has no digits, and every card, code and barcode has some.
  const isName = !/\d/.test(text);
  const press = (e: Press) => {
    const to = { ArrowDown: Math.min(hand + 1, hits.length - 1), ArrowUp: Math.max(hand - 1, 0) }[e.key];
    if (to !== undefined) { e.preventDefault(); setAt(to); return; }
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (!text.trim()) { if (!now && !adding && !sale.current) goNext(); } else if (!isName && at === 0) send(text.trim(), true); else if (ready) hits[hand]?.do(); else setEager(text.trim());
  };
  // Enter was pressed before the answer came.
  useEffect(() => {
    if (!eager) return;
    if (eager !== text.trim()) setEager("");
    else if (ready) { setEager(""); hits[0]?.do(); }
  });
  useDeskKeys({
    search: () => field.current, live: Boolean(opening || (now && now.kind !== "unknown")) && !typed && !adding && panel !== "join", lengths: floor.data?.card_lengths, onScan: send, onEscape: () => safely(clear),
    onType: (letters) => { if (adding || panel === "join") return; setText((t) => t + letters); field.current?.focus(); },
  });
  useEffect(() => {
    if (!now) return;
    const t = setInterval(() => { if (!dialogOpen() && !sale.current) clear(); }, LEFT_ALONE);
    return () => clearInterval(t);
  }, [now, clear]);

  const whole = card && { id: card.person_id, first_name: card.first_name };
  const ours = () => here.current === person;
  /** What was done for somebody may be answered when the next one stands here already. Only whoever still stands here is read again, and nobody comes back by it. */
  const reread = () => { if (person && ours()) read(person); };
  const close = () => { if (ours()) setPanel(undefined); }, again = () => { close(); reread(); };
  const centre = () => {
    if (typed.length > 1) return (
      <Found hits={hits} hand={hand} onHand={setAt} of={found.data && { shown: found.data.people.length, total: found.data.total, more: found.data.more }} none={!ready ? null : now?.kind === "unknown" ? <><strong>{now.words}</strong> Type a name to give it to somebody.</> : isName ? "Nobody by that name." : "Press Enter to look it up as a card."} />
    );
    if (adding) return <NewMember club={club} onRead={(id) => read(id)} onGuest={() => { setAdding(false); setPanel("guest"); }} onClose={clear} />;
    if (opening) return <div className="desk-opening" aria-busy="true"><h2>{opening}</h2><Loading rows={4} /></div>;
    if (panel === "join" && card) return <JoinNow club={club} card={card} onClose={close} onDone={again} />;
    if (now && now.kind !== "unknown") return (
      <PersonNow
        answer={now} club={club} atDesk={atDesk} stray={stray} onAssigned={() => setStray(undefined)} elsewhere={elsewhere} onTakeOver={() => person && take(person, true)} onRead={(id) => go(id)} onAgain={reread} onOpen={(p) => (p === "join" ? safely(() => { setBasket([]); setPanel(p); }) : setPanel(p))}
        selling={basket.length > 0} onNext={goNext} onDone={(answer) => { setNow((was) => (was && whoIs(was) === whoIs(answer) ? answer : was)); refresh(); }} onClear={clear}
      />
    );
    return <Ready club={club} unread={now?.entry && "reason" in now.entry && now.entry.reason === "not_read" ? now.words : undefined} onGuest={guest} onAddGuest={() => setPanel("guest")} onNext={floor.data?.waiting.length ? goNext : undefined} onSample={sample} />;
  };
  return (
    <div className="desk">
      <header className="desk-bar">
        <h1 tabIndex={-1}>Front desk</h1>
        <div className="desk-search" role="search">
          <Icon name="search" size={18} />
          <input
            ref={field} autoFocus type="search" role="combobox" aria-label="Scan a card or type a name" placeholder="Scan a card or type a name" autoComplete="off" spellCheck={false}
            aria-expanded={hits.length > 0} aria-controls="found" aria-activedescendant={hits.length ? `found-${hand}` : undefined} value={text}
            onChange={(e) => { setText(e.target.value); setError(undefined); }} onKeyDown={press}
          />
          <kbd aria-hidden="true">Esc</kbd>
          {hasCamera() && <IconButton icon="camera" label="Scan with the camera" size={20} onClick={() => setLooking(true)} />}
        </div>
        {adds && <Button data-key="N" onClick={() => safely(() => { show(); setAdding(true); })}><Icon name="plus" size={20} /><span>New member</span></Button>}
        <div className="desk-where">
          <span className="when-narrow"><Button data-key="V" onClick={() => setSelling(true)}>Sell</Button></span>
          {points.length > 1 && !small
            ? <Menu label={`Desk: ${point?.name}. Change`} words={`${club.name}, ${point?.name}`} look="quiet" items={choices} />
            : <span className="quiet">{club.name}</span>}
          <AllWorks club={club} />
          <Clock zone={club.time_zone} />
          <Menu words="More" items={[
            ...(sample ? [{ name: "Scan a sample card", do: sample }] : []),
            { name: "Return items", do: () => setPanel("return") }, { name: "Cash drawer", do: () => setPanel("drawer") }, { name: "Check-ins", to: "/entries" }, { name: "Sales", to: "/sales" },
            { name: dark ? "Light screen" : "Dark screen", line: true, do: () => { applyTheme(dark ? "light" : "dark"); setDark(!dark); } },
            ...(onLeave ? [{ name: "Another club", do: onLeave }] : []),
            { name: "Leave the front desk", to: away, line: true },
            ...(small && points.length > 1 ? choices.map((d, n) => (n ? d : { ...d, group: club.name })) : []),
          ]} />
        </div>
      </header>
      <NotWorking club={club} />
      <div className={["desk-body", selling && "selling", basket.length > 0 && "has-sale"].filter(Boolean).join(" ")}>
        <Line club={club} open={person} folds={adding || panel === "join" || Boolean(opening) || Boolean(now && now.kind !== "unknown") || typed.length > 1} onOpen={go} />
        <div className="desk-now">
          {Boolean(error) && <Failed error={error} />}
          {centre()}
        </div>
        <Sell club={club} atDesk={atDesk} card={card ?? undefined} lines={basket} onChange={(lines) => { if (!person || ours()) setBasket(lines); }} onClose={() => setSelling(false)} onDrawer={() => setPanel("drawer")} onSold={reread} onShow={() => setSelling(true)} key={person ?? "nobody"} />
      </div>
      {looking && <ScanWithCamera onClose={() => setLooking(false)} onRead={(code) => { flushSync(() => setLooking(false)); send(code); }} />}
      {panel === "guest" && <GuestDialog club={club} host={card ? { id: card.person_id, name: `${card.first_name} ${card.last_name}` } : null} onClose={close} onDone={(g) => { close(); refresh(); guest(g); }} />}
      {leaving && (
        <Dialog title="Leave this sale?" onClose={() => setLeaving(undefined)}>
          <p>{many(basket.reduce((n, l) => n + l.quantity, 0), "item")} not paid for.</p>
          <footer><Button onClick={() => { const { then } = leaving; flushSync(() => { setLeaving(undefined); setBasket([]); }); sale.current = false; then(); }}>Leave the sale</Button><Button kind="main" data-first onClick={() => setLeaving(undefined)}>Keep selling</Button></footer>
        </Dialog>
      )}
      {panel === "return" && <ReturnFrom club={club} person={card ? { id: card.person_id, name: `${card.first_name} ${card.last_name}` } : undefined} onClose={close} onDone={reread} />}
      {panel === "drawer" && <DrawerDialog club={club} point={point} onClose={close} />}
      {panel === "freeze" && whole && <FreezeNow person={whole} club={club.id} onClose={close} onDone={again} />}
      {panel === "unfreeze" && whole && <EndFreeze person={whole} onClose={again} />}
      {(panel === "plan" || panel === "end" || panel === "free") && whole && <ChangeNow what={panel} person={whole} club={club.id} onClose={again} />}
      {panel === "photo" && whole && <TakePhoto person={whole} onClose={close} onDone={again} />}
    </div>
  );
}

function Clock({ zone }: { zone: string }) {
  const [now, setNow] = useState(() => new Date().toISOString());
  useEffect(() => { const t = setInterval(() => setNow(new Date().toISOString()), 5_000); return () => clearInterval(t); }, []);
  return <time className="desk-clock">{clockThere(now, zone)}</time>;
}

/** Between two people: who is expected, and what is on next. */
function Ready({ club, unread, onGuest, onAddGuest, onNext, onSample }: { club: Club; /** The last scan told nothing about the person who holds the card. */ unread?: string | null; onGuest: (g: Schemas["Guest"]) => void; onAddGuest: () => void; onNext?: () => void; onSample?: () => void }) {
  const guests = useQuery({ queryKey: ["guests", club.id], queryFn: () => ask(api.GET("/v1/desk/guests", { params: { query: { club_id: club.id } } })) });
  const expected = guests.data?.filter((g) => !g.used_at && !g.cancelled_at) ?? [];
  return (
    <div className="desk-ready">
      {unread ? <div className="verdict again" role="status"><Icon name="stop" size={28} /><div><strong>Scan it again</strong><span>{unread.replace(/ Scan it again\.$/, "")} This says nothing about the person.</span></div></div> : <h2>Ready to scan</h2>}
      <div className="desk-acts">{onSample && <Button kind="main" onClick={onSample}>Scan a sample card</Button>}{onNext && <Button kind={onSample ? undefined : "main"} onClick={onNext}>Next in line</Button>}<Button onClick={onAddGuest}>Add a guest</Button></div>
      <NextClasses club={club} most={8} onFresh={() => undefined} />
      <NotLetIn club={club.id} />
      {expected.length > 0 && (
        <section className="desk-expected" aria-label="Guests expected today">
          <h2>Guests expected today</h2>
          <ul>{expected.map((g) => <li key={g.id}><span><strong>{g.name}</strong>{g.host && <small>Guest of {g.host}</small>}</span><Button small onClick={() => onGuest(g)}>Open</Button></li>)}</ul>
        </section>
      )}
    </div>
  );
}
