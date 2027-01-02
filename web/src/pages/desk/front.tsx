import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { type KeyboardEvent as Press, useCallback, useDeferredValue, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import { Link, useNavigate } from "react-router";
import api, { ask, Failure, type Schemas } from "../../api";
import { useGone, useKept, useKeptInTurn, useKeptEach } from "../../kept";
import { firstOf, placeOf } from "../../areas";
import { count, many } from "../../format";
import { useMay, useSession } from "../../session";
import { applyTheme, theme } from "../../theme";
import { Button, Dialog, Failed, Icon, IconButton, Loading, Menu, toast } from "../../ui";
import { say } from "../screens/look";
import { useScreens } from "../screens/use";
import { AnswerBand } from "./answer";
import { hasCamera, ScanWithCamera } from "./camera";
import { ChangeNow } from "./change";
import { NextClasses } from "./classes";
import { Clock, clockThere, desksOf, POINT, pointsOf, useOneClub, usePoints } from "./common";
import { DrawerDialog } from "./drawer";
import { Found, guestHit, type Hit, itemHit, personHit } from "./found";
import { EndFreeze, FreezeNow } from "./freeze";
import { putBack, useDeskKeys } from "./keys";
import { useSample } from "./sample";
import { Line, type Sent, useFloor } from "./line";
import { JoinNow, NewMember } from "./new-member";
import { type Answer, GuestDialog, type Panel, PersonNow } from "./person-now";
import { TakePhoto } from "./photo";
import { ReturnFrom } from "./return";
import { type Line as Taken, oneMore, Sell } from "./sell";
import { play, setSound, soundOn, useSpeaker } from "./sound";
import { NotLetIn } from "./last-entries";
import { isOfCode, ofStranger, shortWhy } from "./why";
import { DESK_WINDOW } from "./window";
import { AllWorks, NotWorking } from "./working";
import "../desk.css";

type Club = Schemas["Club"];
const phone = window.matchMedia("(max-width: 820px)"), tight = window.matchMedia("(max-width: 1240px)"), turns = (tell: () => void) => { for (const m of [phone, tight]) m.addEventListener("change", tell); return () => { for (const m of [phone, tight]) m.removeEventListener("change", tell); }; };
/** Nobody's page stays open to the lobby for longer than this. */
const LEFT_ALONE = 120_000;
/** An answer that takes longer says so, and whoever was scanned before does not stand there meanwhile. */
const CHECKING = 400;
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

/** Where leaving the desk leads. Whoever has a place in the desk only has none. */
function useAway() {
  const to = firstOf(useSession().data, "/desk");
  return to === undefined ? undefined : placeOf(to);
}
/** Out of the desk, always in sight and with the name of the page it opens. */
const Out = ({ onPress }: { /** Something here is not finished. */ onPress?: (to: string) => void }) => {
  const away = useAway();
  return away && <Link className="button plain desk-out" to={away.to} onClick={(e) => { if (onPress) { e.preventDefault(); onPress(away.to); } }}><Icon name="leave" size={18} /><span>{away.name}</span></Link>;
};

/** Asked once on a computer, which then keeps it. */
function WhichClub({ clubs, onChoose }: { clubs: Club[]; onChoose: (id: string) => void }) {
  const [text, setText] = useState("");
  const [hand, setHand] = useState(0);
  const wanted = text.trim().toLowerCase(), all = clubs.filter((c) => c.name.toLowerCase().includes(wanted));
  const hits: Hit[] = all.slice(0, 10).map((c) => ({ id: c.id, do: () => onChoose(c.id), row: <strong>{c.name}</strong> }));
  return (
    <div className="desk choosing">
      <Out />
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
    </div>
  );
}

function Desk({ club, onLeave }: { club: Club; onLeave?: () => void }) {
  const client = useQueryClient();
  const [kept, setKept] = useState(() => localStorage.getItem(POINT));
  const chosen = (of: Schemas["Point"][]) => of.find((p) => p.id === kept) ?? of[0];
  const points = desksOf(usePoints(club.id).data), gone = useGone();
  const point = chosen(points), small = useSyncExternalStore(turns, () => phone.matches), narrow = useSyncExternalStore(turns, () => tight.matches);
  // On a phone the bar has no room for the name of the desk, so the choice stands under More.
  const choices = points.map((p) => ({ name: p.name, on: p === point, do: () => { localStorage.setItem(POINT, p.id); setKept(p.id); } }));
  // A card can be read before the desks are known. The visit needs its desk, and without an answer the person still comes in.
  const atDesk = async () => (point ?? chosen(desksOf(await Promise.race([client.ensureQueryData(pointsOf(club.id)).catch(() => undefined), gone]))))?.id;
  const deskNow = useRef<string>(undefined);
  deskNow.current = point?.id;
  const [text, setText] = useState("");
  const [now, setNow] = useState<Answer>();
  /** Whose card is on its way. Nobody else's stands there meanwhile, so no key reaches the wrong person. */
  const [opening, setOpening] = useState<string>();
  const [error, setError] = useState<unknown>();
  /** A card that was scanned and nobody has yet. It stays in hand until somebody else is scanned. */
  const [stray, setStray] = useState<string>();
  /** What was scanned last and nobody has. When the same comes once more, it was read whole. */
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
  const adds = useMay("people.write"), away = useAway(), navigate = useNavigate();
  const [loud, setLoud] = useState(soundOn), [checking, setChecking] = useState(false);
  const asked = useRef(0), answers = useRef(0), late = useRef<number>(undefined);
  useSpeaker();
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
    const at = deskNow.current, look = (point_id?: string) => ask(api.GET("/v1/desk/people/{id}", { params: { path: { id }, query: { club_id: club.id, point_id } } }));
    try {
      const fresh = await look(at);
      if (mine !== turn.current) return;
      setOpening(undefined);
      // A refusal is settled by what is read now. That somebody came in stays said.
      setNow((was) => (same && was?.entry?.let_in ? { ...was, card: fresh } : { kind: "person", card: fresh, again: false, entry: came && { id: came.entry_id, happened_at: came.happened_at, let_in: true, overruled: Boolean(came.note), note: came.note } }));
      // Nobody waits for the desks. What another system says can depend on the desk, so it is read once more with it.
      if (!at) atDesk().then((desk) => (desk ? look(desk) : undefined)).then((card) => { if (card && mine === turn.current) setNow((was) => was && { ...was, card }); }, () => undefined);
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
  /** An unknown card is seen to once somebody here has opened it. */
  const [opened, setOpened] = useState<string[]>([]);
  // The server before an update does not say whom a screen sent here.
  const came = floor.data?.sent ?? [], sent = came.filter((s) => !opened.includes(s.entry_id));
  const openSent = (s: Sent) => {
    if (s.guest) { guest(s.guest); return; }
    safely(() => { show({ kind: "unknown", again: false, sent: s.happened_at, why: s.reason }); setStray(undefined); setOpened((all) => [...all, s.entry_id]); });
  };
  // Whoever is refused at a door or at a screen nobody stands at is heard here. One that another desk has already is heard there.
  const standing = useRef<Set<string>>(undefined), refused = useRef(new Set<string>());
  useEffect(() => {
    if (!floor.data) return;
    const all = floor.data.waiting, before = standing.current;
    standing.current = new Set([...all.map((w) => w.person_id), ...came.map((s) => s.entry_id)]);
    if (before && (came.some((s) => !before.has(s.entry_id)) || all.some((w) => !before.has(w.person_id) && !w.taken_by && w.reason !== "ok" && !refused.current.has(w.person_id) && here.current !== w.person_id))) void play("no");
    for (const id of [...refused.current]) if (before?.has(id) && !standing.current.has(id)) refused.current.delete(id);
  }, [floor.data]);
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
  const scan = useKeptInTurn(async ({ value, hand }: { value: string; hand?: boolean }, key) => ask(api.POST("/v1/desk/scan", { headers: key, keepalive: true, body: { club_id: club.id, point_id: await atDesk(), text: value, again: unread.current === value, by_hand: hand } })), (answer, { value, hand }) => {
    refresh();
    answered();
    const cut = isOfCode(answer.entry?.reason);
    unread.current = answer.kind === "unknown" ? value : undefined;
    if (answer.card && !answer.entry?.let_in) refused.current.add(answer.card.person_id);
    const a = answer.card, who = a ? `${a.first_name} ${a.last_name}` : answer.guest?.name;
    // A number that was typed is a search, and only a person has an answer.
    if (!answer.item && (who || !hand)) play(cut ? "again" : answer.guest ? (answer.guest.used_at || answer.guest.cancelled_at ? "no" : "yes") : answer.entry?.let_in ? "yes" : "no");
    // What is being filled in stays. The scan is still done, and is said.
    const others = sale.current && now !== undefined && a?.person_id !== person;
    if (dialogOpen() || adding || panel === "join" || (others && !answer.item)) {
      toast(answer.item ? `${answer.item.name} was not added. Finish what's on the screen first.` : !who ? answer.words ?? "Card not recognized." : answer.entry?.let_in ? `${who} is checked in.` : `${who}: ${a ? shortWhy(a.decision.reason).toLowerCase() : "expected guest"}.`);
    } else if (answer.item) add(answer.item);
    // Whatever was typed since is a name or the next scan, and keeps its letters.
    else { show({ ...answer, scan: ++answers.current, ofCode: cut, code: value }, true, true); setStray(answer.may_give ? value : undefined); if (cut) field.current?.focus(); else if (answer.kind === "unknown") setText((t) => t || value); }
  }, (e, { value }) => {
    answered();
    play("no");
    // Without an answer nobody is checked in, and the answer of the one before is not theirs.
    if (!busy()) setNow(undefined);
    setError(e); setText((t) => t || value);
  });
  /** What is open here is not put away by a scan. */
  const busy = () => dialogOpen() || adding || panel === "join" || sale.current;
  const answered = () => { asked.current--; if (!asked.current) { clearTimeout(late.current); setChecking(false); } };
  const send = (value: string, hand?: boolean) => {
    if (!asked.current++) late.current = window.setTimeout(() => setChecking(true), CHECKING);
    scan({ value, hand }); setText(""); setError(undefined);
    // At once, so that the next key finds an empty field however busy the page is.
    if (field.current?.value) putBack(field.current, "");
  };
  useEffect(() => () => clearTimeout(late.current), []);
  /** To another page. What is in the basket is asked about first. */
  const leaveTo = (to: string) => (basket.length ? { do: () => safely(() => navigate(to)) } : { to });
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
  const enter = (value: string) => {
    if (!value) { if (!now && !adding && !sale.current) goNext(); }
    // Which hit was chosen belongs to the letters it was found for.
    else if (/\d/.test(value) && (at === 0 || typed !== value)) send(value, true); else if (ready && typed === value) hits[hand]?.do(); else setEager(value);
  };
  const press = (e: Press) => {
    const to = { ArrowDown: Math.min(hand + 1, hits.length - 1), ArrowUp: Math.max(hand - 1, 0) }[e.key];
    if (to !== undefined) { e.preventDefault(); setAt(to); return; }
    if (e.key !== "Enter") return;
    e.preventDefault();
    enter(field.current!.value.trim());
  };
  // Enter was pressed before the answer came.
  useEffect(() => {
    if (!eager) return;
    if (eager !== text.trim()) setEager("");
    else if (ready) { setEager(""); hits[0]?.do(); }
  });
  useDeskKeys({
    search: () => field.current, live: Boolean(opening || (now && now.kind !== "unknown")) && !typed && !adding && panel !== "join", lengths: floor.data?.card_lengths, onScan: send, onEscape: () => safely(clear),
    onType: (letters) => { if (adding || panel === "join") return; if (field.current) { putBack(field.current, field.current.value + letters); field.current.focus(); } },
    onEnter: (value) => { if (adding || panel === "join") return; field.current?.focus(); enter(value.trim()); },
  });
  useEffect(() => {
    if (!now) return;
    const t = setInterval(() => { if (!dialogOpen() && !sale.current) clear(); }, LEFT_ALONE);
    return () => clearInterval(t);
  }, [now, clear]);

  const switchSound = () => { setSound(!loud); setLoud(!loud); if (!loud) play("yes"); };
  const whole = card && { id: card.person_id, first_name: card.first_name };
  const ours = () => here.current === person;
  /** What was done for somebody may be answered when the next one stands here already. Only whoever still stands here is read again, and nobody comes back by it. */
  const reread = () => { if (person && ours()) read(person); };
  const close = () => { if (ours()) setPanel(undefined); }, again = () => { close(); reread(); };
  /** The photo was the last thing missing, so whoever stood here is checked in with it, also when somebody else is here by now. */
  const each = useKeptEach();
  const admit = async (id: string) => {
    try {
      const entry = await each(id, async (key) => ask(api.POST("/v1/desk/entries", { headers: key, body: { club_id: club.id, point_id: await atDesk(), person_id: id, let_in: true } })));
      if (here.current === id) setNow((was) => (was && whoIs(was) === id ? { ...was, entry, again: false } : was));
    } catch (e) { if (here.current === id) setError(e); }
    if (here.current === id) read(id); else refresh();
  };
  /** Somebody of the family was pressed. When the card has just checked in the one who stands here, it was the card of another. */
  const kin = (id: string, was?: { id: string; let_in: boolean } | null) => {
    if (!now?.scan || !was?.let_in || now.again || now.instead || !card) { go(id); return; }
    const before = { id: card.person_id, name: card.first_name };
    void each(`${was.id} ${id}`, (key) => ask(api.POST("/v1/desk/entries/{id}/instead", { params: { path: { id: was.id } }, headers: key, body: { person_id: id } }))).then(
      (entry) => ask(api.GET("/v1/desk/people/{id}", { params: { path: { id }, query: { club_id: club.id } } })).then((whole) => { show({ kind: "person", again: false, words: entry.words, card: whole, guest: null, item: null, entry, instead: before }); refresh(); }),
      (e) => { setError(e); go(id); },
    );
  };
  const centre = () => {
    if (checking && !busy()) return <div className="desk-person" aria-busy="true"><AnswerBand look="wait" word="Checking" why="One moment." /></div>;
    // Nobody has this card. Its number stays in the field, and the letters of a name take its place.
    if (now?.kind === "unknown" && !now.ofCode && typed === text.trim() && typed === now.code && !hits.length) return <div className="desk-person">{now.may_give ? <AnswerBand key={now.scan} look="yet" word="Card not recognized" why="Search for a member to link it to." /> : <AnswerBand key={now.scan} look="yet" word="Not checked in yet" why={now.words} />}</div>;
    if (typed.length > 1) return (
      <Found hits={hits} hand={hand} onHand={setAt} of={found.data && { shown: found.data.people.length, total: found.data.total, more: found.data.more }} none={!ready ? null : isName ? "Nobody by that name." : "Press Enter to look it up as a card number."} />
    );
    if (now?.sent) return <div className="desk-person"><AnswerBand look="yet" word={ofStranger(now.why ?? "")} why={`Scanned at the entrance at ${clockThere(now.sent, club.time_zone)}. Scan the card here, or search for the member.`} /></div>;
    if (adding) return <NewMember club={club} onRead={(id) => read(id)} onGuest={() => { setAdding(false); setPanel("guest"); }} onClose={clear} />;
    if (opening) return <div className="desk-opening" aria-busy="true"><h2>{opening}</h2><Loading rows={4} /></div>;
    if (panel === "join" && card) return <JoinNow club={club} card={card} onClose={close} onDone={again} />;
    if (now && now.kind !== "unknown") return (
      <PersonNow
        answer={now} club={club} atDesk={atDesk} stray={stray} onAssigned={() => setStray(undefined)} elsewhere={elsewhere} onTakeOver={() => person && take(person, true)} onRead={(id) => go(id)} onKin={kin} onAgain={reread} onOpen={(p) => (p === "join" ? safely(() => { setBasket([]); setPanel(p); }) : setPanel(p))}
        selling={basket.length > 0} onNext={goNext} onDone={(answer) => { setNow((was) => (was && whoIs(was) === whoIs(answer) ? answer : was)); refresh(); }} onClear={clear}
      />
    );
    return <Ready club={club} unread={now?.ofCode ? now : undefined} onGuest={guest} onAddGuest={() => setPanel("guest")} onNext={floor.data?.waiting.length ? goNext : undefined} onSample={sample} />;
  };
  return (
    <div className="desk">
      <header className="desk-bar">
        <Out onPress={basket.length ? (to) => safely(() => navigate(to)) : undefined} />
        <h1 tabIndex={-1}>Front desk</h1>
        <div className="desk-search" role="search">
          <Icon name="search" size={18} />
          <input
            ref={field} autoFocus type="search" role="combobox" aria-label="Scan a card or type a name" placeholder="Scan or type a name" autoComplete="off" spellCheck={false}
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
          {!narrow && <Button onClick={() => safely(() => navigate("/desk/scan"))}>Scan mode</Button>}
          <AllWorks club={club} />
          {!small && <button type="button" className="icon-button desk-sound" aria-pressed={loud} aria-label="Sound" title={loud ? "Sound on" : "Sound off"} onClick={switchSound}><Icon name={loud ? "sound" : "silent"} size={20} /></button>}
          <Clock zone={club.time_zone} />
          <Menu words="More" items={[
            ...(sample ? [{ name: "Scan a sample card", do: sample }] : []),
            { name: "Return items", do: () => setPanel("return") }, { name: "Cash drawer", do: () => setPanel("drawer") }, ...(narrow ? [{ name: "Scan mode", ...leaveTo("/desk/scan") }] : []), { name: "Check-ins", ...leaveTo("/entries") }, { name: "Sales", ...leaveTo("/sales") },
            ...(small ? [{ name: loud ? "Sound off" : "Sound on", line: true, do: switchSound }] : []),
            { name: dark ? "Light screen" : "Dark screen", line: !small, do: () => { applyTheme(dark ? "light" : "dark"); setDark(!dark); } },
            ...(onLeave ? [{ name: "Another club", do: onLeave }] : []),
            ...(away ? [] : [{ name: "Your account", line: true, ...leaveTo("/account") }]),
            ...(small && points.length > 1 ? choices.map((d, n) => (n ? d : { ...d, group: club.name })) : []),
          ]} />
        </div>
      </header>
      <NotWorking club={club} />
      <div className={["desk-body", selling && "selling", basket.length > 0 && "has-sale"].filter(Boolean).join(" ")}>
        <Line club={club} open={person} sent={sent} onSent={openSent} folds={adding || panel === "join" || Boolean(opening) || Boolean(now && (now.kind !== "unknown" || now.sent)) || typed.length > 1} onOpen={go} />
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
      {panel === "photo" && whole && <TakePhoto person={whole} onClose={close} onDone={() => { if (card?.decision.reason === "photo" && !now?.entry?.let_in) { close(); void admit(whole.id); } else again(); }} />}
    </div>
  );
}

/** Between two people: who is expected, and what is on next. */
function Ready({ club, unread, onGuest, onAddGuest, onNext, onSample }: { club: Club; /** The last scan told nothing about the person who holds the card. */ unread?: Answer; onGuest: (g: Schemas["Guest"]) => void; onAddGuest: () => void; onNext?: () => void; onSample?: () => void }) {
  const guests = useQuery({ queryKey: ["guests", club.id], queryFn: () => ask(api.GET("/v1/desk/guests", { params: { query: { club_id: club.id } } })) });
  const { words } = useScreens(club.id).screens;
  const expected = guests.data?.filter((g) => !g.used_at && !g.cancelled_at) ?? [];
  return (
    <div className="desk-ready">
      {unread ? <AnswerBand key={unread.scan} look="again" word={say(words, "again")} why={unread.words} /> : <h2>Ready to scan</h2>}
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
