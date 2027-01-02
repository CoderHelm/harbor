import { type FormEvent, type ReactNode, useEffect, useRef, useState } from "react";
import api, { ask, Failure, onceFor, type Schemas } from "../../api";
import { many, money, month, past, phone } from "../../format";
import { useOpen } from "../../kept";
import { useMay } from "../../session";
import { useCan } from "../billing/shared";
import { Button, Dialog, Facts, Failed, Field, Menu, PersonField, type Someone, TextButton, Tick, toast } from "../../ui";
import { Say } from "../adult";
import { inWords } from "../schedule/data";
import { clockOf } from "../schedule/plan";
import { useAddFile } from "./add-file";
import { canCome, Family, Instead } from "./family";
import { TakePhotos } from "./photo";
import { AnswerBand, type Look } from "./answer";
import type { What } from "./change";
import { NextClasses } from "./classes";
import { LastEntries } from "./last-entries";
import { clockThere, dayThere, Face, type Here, todayThere, useChange } from "./common";
import { DeskPayment } from "./pay";
import { say, type Screens } from "../screens/look";
import { useScreens } from "../screens/use";
import { OldPhoto, Portrait } from "./portrait";
import { Reasons } from "./reasons";
import { isAskedLater, isForManager, isOver, isSettled, isUnanswered, longWhy, shortWhy } from "./why";

/** What is known of the visit that is shown. */
type Visit = Pick<Schemas["EntryRow"], "id" | "happened_at" | "let_in" | "overruled" | "note"> & Partial<Pick<Schemas["EntryRow"], "reason" | "words">>;
export type Answer = Omit<Schemas["ScanAnswer"], "entry" | "may_give"> & { may_give?: boolean; entry?: Visit | null; /** Which scan of this desk it answers, and what was scanned. */ scan?: number; code?: string; /** It is about the code and not about the person. */ ofCode?: boolean; /** Whose check-in by the same card was taken back for this one. */ instead?: { id: string; name: string }; /** When a screen sent somebody here whose card is nobody's. */ sent?: string; why?: string };
type Card = Schemas["DeskCard"];
type Club = Schemas["Club"];
/** What opens over the desk for whoever stands there. */
export type Panel = "freeze" | "unfreeze" | "join" | "photo" | "guest" | "return" | What;
type Its = { answer: Answer; club: Club; /** The desk this is done at. */ atDesk: Here; /** A card that was scanned and is nobody's yet. */ stray?: string; onAssigned: () => void; /** Reads the person again who stands here, after something was done for them. */ onAgain: () => void; onRead: (id: string) => void; /** Somebody of the family was pressed. */ onKin: (id: string, was?: Visit | null) => void; onOpen: (panel: Panel) => void; /** Something is in the basket, so Enter goes nowhere. */ selling?: boolean; onNext: () => void; onDone: (answer: Answer) => void; onClear: () => void; /** Another desk that has them. */ elsewhere?: string; onTakeOver: () => void };

const letIn: Record<string, string[]> = {
  owes: ["Will pay today", "Their bank is looking into it", "Agreed with a manager"], unsigned: ["A parent is on the way", "Signs after the class"],
  outside_hours: ["Early for a class", "Agreed with a manager"],
  ask_desk: ["Checked in the current system", "Agreed with a manager"], copy_old: ["Checked in the current system", "Agreed with a manager"],
};
/** A visit is taken back for so long. The server has the last word. */
const UNDO = 9 * 60_000;
const notToday = ["Left without checking in", "Will come back another day", "Did not follow the house rules"];

/** The person at the desk: may they come in, why, and the one button that settles it. */
export function PersonNow(its: Its) {
  const { answer } = its;
  return answer.guest ? <GuestNow key={answer.guest.id} guest={answer.guest} {...its} /> : answer.card ? <MemberNow key={answer.card.person_id} card={answer.card} {...its} /> : null;
}

/** A button with the key that presses it. */
const Key = ({ k, children, ...rest }: React.ComponentProps<typeof Button> & { k?: string }) => <Button {...rest} data-key={k}>{children}{k && <kbd aria-hidden="true">{k}</kbd>}</Button>;

/** A time alone is no sentence. */
const line = (at: string, ...rest: (string | false | null | undefined)[]) => { const more = rest.filter(Boolean).join(" "); return more ? `${at}. ${more}` : at; };

/** Has no membership and stands here for the family, as a parent does who pays for the children. */
const bringsOthers = (card: Card) => card.decision.reason === "no_membership" && card.household.some((k) => k.child && k.reason !== "no_membership");

/** The answer in a few words, and under it the reason with what speaks for them. The person and the next in line can read it too. */
function verdict(card: Card, entry: Visit | null | undefined, again: boolean, zone: string, currency: string, /** A child nobody came with. */ alone: boolean, { words: own, amount }: Screens): [word: string, why: ReactNode, look: Look] {
  const { allowed, reason, plan, words } = card.decision, soon = card.classes.find((c) => c.state !== "waiting"), last = card.last_in;
  const today = last && dayThere(last, zone) === todayThere(zone) && (!entry || last < entry.happened_at) ? clockThere(last, zone) : undefined;
  const place = reason === "booked" ? inWords(words) : soon && `${soon.name} at ${clockOf(soon.starts_local)}${soon.space ? `, ${soon.space}` : ""}.`;
  if (entry?.let_in) {
    const at = clockThere(entry.happened_at, zone);
    // That nobody answered is said each time, also when they are read again.
    if (isUnanswered(entry.reason) && !entry.overruled) return [say(own, "checked_in"), line(again ? `Already checked in at ${at}` : at, inWords(entry.words ?? words)), "yes"];
    return [say(own, "checked_in"), line(again ? `Already checked in at ${at}` : at, today && `Earlier today at ${today}.`, entry.overruled && entry.note ? `${entry.note}.` : place), "yes"];
  }
  if (allowed) return ["Ready to check in", [today && `Last check-in at ${today}.`, words !== plan && inWords(words)].filter(Boolean).join(" "), "yes"];
  if (isAskedLater(reason)) return ["Not asked yet", longWhy(card, currency), "wait"];
  if (reason === "photo") return ["Photo needed", alone ? "Ask a parent for a photo next time." : "Take a photo to finish checking in.", "yet"];
  if (bringsOthers(card)) return ["Not a member", "Tick who is here to check them in.", "no"];
  if (isForManager(reason)) return [say(own, "cannot"), <ForManager why={inWords(words)} />, "no"];
  const why = longWhy(card, currency, amount), speaks = soon && `Booked for ${soon.name} at ${clockOf(soon.starts_local)}.`;
  const said = [why, speaks].filter(Boolean).join(" ");
  return isSettled(reason) ? [say(own, "not_yet"), said, "yet"] : [say(own, "cannot"), said, "no"];
}

/** Why somebody is blocked is between them and the club, so it is read only once it is asked for, and closes with the next scan. */
function ForManager({ why }: { why: string }) {
  const [told, setTold] = useState(false);
  return <>Please ask a manager. {told ? why : <TextButton onClick={() => setTold(true)}>Why</TextButton>}</>;
}

function MemberNow({ card, answer, club, atDesk, stray, onAssigned, onKin, onAgain: reread, onOpen, selling, onNext, onDone, elsewhere, onTakeOver }: Its & { card: Card }) {
  const name = `${card.first_name} ${card.last_name}`, id = card.person_id, { allowed, reason, plan } = card.decision;
  const { screens } = useScreens(club.id);
  const entry = answer.entry, inside = Boolean(entry?.let_in), later = isAskedLater(reason) && !inside, refused = !allowed && !inside && !later;
  const title = useRef<HTMLHeadingElement>(null);
  const [asking, setAsking] = useState<"in" | "out" | "lend" | "photo">();
  const can = useCan(club.id), sells = can("memberships.sell"), overrules = can("memberships.except"), books = can("bookings.write"), changes = can("memberships.write") && !isOver(reason);
  const files = useMay("documents.write"), file = useAddFile(id);
  const settle = useSettle(card, club, atDesk, reread);
  const undo = async (e: Visit) => { await ask(api.POST("/v1/desk/entries/{id}/undo", { params: { path: { id: e.id } }, headers: onceFor(e.id, 1) })); onDone({ ...answer, entry: undefined, again: false }); };
  const write = useChange(async (body: { let_in: boolean; note?: string; photo?: Schemas["WithoutPhoto"] }, key) => ask(api.POST("/v1/desk/entries", { headers: key, body: { club_id: club.id, point_id: await atDesk(), person_id: id, ...body } })), {
    done: (made) => {
      setAsking(undefined);
      onDone({ ...answer, entry: made, again: false });
      toast(made.let_in ? `${name} is checked in.` : `${name} was not checked in.`, () => undo(made));
    },
    // Another system may have said yes only now, and a photo is asked for after its yes. The card then says so.
    failed: (e) => { if (e instanceof Failure && e.field === "photo") reread(); },
  });
  const [pictures, setPictures] = useState<{ ids: string[]; of: { id: string; first_name: string; about?: string }[] }>();
  const together = useChange(async ({ ids, skip }: { ids: string[]; skip: string[] }, key) => ask(api.POST("/v1/desk/entries/family", { headers: key, body: { club_id: club.id, point_id: await atDesk(), person_id: id, people: ids.map((p) => ({ person_id: p, photo: skip.includes(p) ? "skipped" as const : undefined })) } })), {
    fresh: ["floor", "entries"], done: (made) => {
      const named = (p: string) => p === id ? card.first_name : card.household.find((k) => k.person_id === p)?.name.split(" ")[0] ?? "";
      const names = made.filter((m) => m.entry?.let_in).map((m) => named(m.person_id)), missing = made.filter((m) => m.decision.reason === "photo").map((m) => m.person_id);
      if (names.length) toast(`${names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)} are` : `${names[0]} is`} checked in.`);
      for (const m of made) if (!m.entry?.let_in && !missing.includes(m.person_id)) toast(`${named(m.person_id)} was not checked in: ${shortWhy(m.decision.reason).toLowerCase()}.`);
      // Another system may have said yes only now, and a photo is asked for after its yes.
      if (missing.length && grownUp(made.map((m) => m.person_id))) photograph(missing, missing);
      else if (missing.length) together.go({ ids: missing, skip: missing });
      reread();
    },
  });
  const ages = (p: string) => p === id ? { name: card.first_name, child: card.child, age: card.age } : card.household.find((k) => k.person_id === p);
  /** Whether somebody is there who can decide about the photo of a child. */
  const grownUp = (ids: string[]) => ids.some((p) => ages(p)?.child === false) || card.household.some((k) => k.inside && !k.child);
  const photograph = (ids: string[], faces: string[]) => setPictures({ ids, of: faces.map((p) => ({ id: p, first_name: ages(p)?.name.split(" ")[0] ?? "", about: ages(p)?.child && ages(p)?.age != null ? `${ages(p)!.age} years old` : undefined })) });
  const takeBack = useChange((e: Visit) => undo(e));
  const assign = useChange((value: string, key) => ask(api.POST("/v1/people/{id}/cards", { params: { path: { id } }, headers: key, body: { value, kind: "card" } })), { fresh: ["cards"], done: () => { toast(`The card is ${card.first_name}'s now.`); onAssigned(); } });
  const loan = useChange((item: string, key) => ask(api.POST("/v1/desk/loans", { headers: key, body: { club_id: club.id, person_id: id, item } })), { done: (l) => { setAsking(undefined); toast(`${l.item} is lent to ${card.first_name}.`); reread(); } });
  const back = useChange((l: Schemas["Loan"], key) => ask(api.POST("/v1/desk/loans/{id}/return", { params: { path: { id: l.id } }, headers: key })), { done: (_, l) => { toast(`${l.item} was returned.`); reread(); } });
  const attend = useChange((c: Schemas["TodayClass"], key) => ask(api.POST("/v1/schedule/sessions/{id}/attendance", { params: { path: { id: c.session_id } }, headers: key, body: { marks: [{ booking_id: c.booking_id, state: "attended" }] } })), { fresh: ["schedule"], done: (_, c) => { toast(`${card.first_name} is checked in to ${c.name}.`); reread(); } });
  const done = useChange((note: string, key) => ask(api.POST("/v1/desk/notes/{id}/done", { params: { path: { id: note } }, headers: key })), { done: reread });
  // The name is said by a screen reader, and the letters press the buttons instead of filling the field.
  useEffect(() => { title.current?.focus(); }, [id]);

  // The parent decides about a photo of a child. Whoever of the household came in today is taken to be there, and staff can say so too.
  const [withParent, setWithParent] = useState(false), [here, setHere] = useState<string[]>([]), others = here.length > 0;
  const alone = card.child && !withParent && !card.household.some((h) => (h.inside || here.includes(h.person_id)) && !h.child);
  // Whoever stands here comes in together with the others who are ticked.
  const self = { person_id: id, name, age: card.age, child: card.child, born: card.born, photo: card.photo, allowed, reason, inside }, me = !inside && (later || canCome(self)) ? self : undefined, joined = Boolean(me) && others;
  const [word, why, look] = verdict(card, entry, answer.again, club.time_zone, club.currency, alone, screens);
  const debt = card.payers.find((p) => p.overdue_minor > 0) ?? card.payers.find((p) => p.owes_minor > 0), sum = debt && money(debt.overdue_minor || debt.owes_minor, club.currency);
  const papers = refused && reason === "unsigned", owing = refused && reason === "owes" && debt, first = card.classes.find((c) => c.state === "booked");
  const faceless = refused && reason === "photo", declines = `No photo, ${card.child ? "parent’s" : "their"} choice`, skip = () => write.go({ let_in: true, photo: "skipped" });
  const brings = bringsOthers(card);
  const pays = debt && !debt.hold && <Key k="P" kind={owing ? "main" : undefined} onClick={() => settle.pay(debt.person_id)}>Take {sum}</Key>;
  const buys = !card.restricted.includes("buy");
  const joins = buys && <Key k="R" kind={refused && isOver(reason) && !brings ? "main" : undefined} onClick={() => onOpen("join")}>{reason === "ended" ? "Renew" : refused && isOver(reason) ? "Sell a membership" : "New membership"}</Key>;
  const failed = write.error && !asking && !write.wrong("photo") ? write.error : together.error ?? takeBack.error ?? assign.error ?? back.error ?? attend.error ?? done.error;
  const about = [card.goes_by && `Goes by ${card.goes_by}`, plan ?? (isOver(reason) && !brings && "No membership"), card.age != null && card.age < 18 && `${card.age} years old`, card.home_club !== club.name && card.home_club, !brings && card.joined_on && `member since ${month(card.joined_on, true)}`].filter(Boolean).join(", ").replace(/^m/, "M");
  return (
    <article className="desk-person" aria-label={name}>
      <AnswerBand
        key={`${answer.scan} ${entry?.id}`} look={look} word={word}
        why={owing && owing.declined_on ? <>{why} The last payment was declined on {past(owing.declined_on)}.</> : why}
        aside={entry?.let_in && Date.now() - Date.parse(entry.happened_at) < UNDO && <TextButton disabled={takeBack.busy} onClick={() => takeBack.go(entry)}>Undo</TextButton>}
        face={<Portrait of={card} name={name} onTake={faceless || screens.no_photo === "off" ? undefined : () => onOpen("photo")} />}
        who={<><h2 ref={title} tabIndex={-1}>{name}</h2><p>{about}</p><OldPhoto of={card} zone={club.time_zone} screens={screens} onTake={() => onOpen("photo")} /></>}
      >
        {!joined && (refused || later || (allowed && !entry) || (inside && first && books)) && <>
          {((allowed && !entry) || later) && <Key k={selling ? undefined : "Enter"} kind="main" busy={write.busy} onClick={() => write.go({ let_in: true })}>Check in</Key>}
          {faceless && (alone ? <><Key k="K" kind="main" busy={write.busy} onClick={skip}>Check in without a photo</Key><Button onClick={() => setWithParent(true)}>A parent is here</Button></>
            : <><Key k="T" kind="main" onClick={() => onOpen("photo")}>Take a photo</Key><Key k="K" busy={write.busy} onClick={skip}>Skip for today</Key><Button onClick={() => setAsking("photo")}>{declines}</Button></>)}
          {papers && settle.sign(true)}
          {owing && pays}
          {refused && isOver(reason) && sells && joins}
          {refused && reason === "frozen" && sells && <Key k="F" kind="main" onClick={() => onOpen("unfreeze")}>End the freeze</Key>}
          {refused && !faceless && !brings && !isForManager(reason) && (overrules ? <Key k="L" onClick={() => setAsking("in")}>Check in anyway</Key> : <span>{papers || (owing && pays) || (sells && (isOver(reason) || reason === "frozen")) ? "Or ask a manager." : "Please ask a manager."}</span>)}
          {inside && first && books && <Key k="C" kind="main" busy={attend.busy} onClick={() => attend.go(first)}>Check in to {first.name}</Key>}
        </>}
      </AnswerBand>
      {elsewhere && <p className="desk-with" role="status">{elsewhere} is helping them.<Button small onClick={onTakeOver}>Take over</Button></p>}
      {stray && <p className="desk-with" role="status">Card {stray} is not linked to anyone yet.<Button small busy={assign.busy} onClick={() => assign.go(stray)}>Link to {card.first_name}</Button></p>}
      {debt?.hold && <p className="desk-with" role="status">{debt.hold}</p>}
      {settle.told}
      {failed && <Failed error={failed} />}
      {settle.dialogs}
      {answer.instead && <Instead was={answer.instead.name} busy={together.busy} onBoth={() => together.go({ ids: [answer.instead!.id], skip: [] })} />}
      {card.household.length > 0 && <Family card={card} me={me} here={here} onHere={setHere} zone={club.time_zone} currency={club.currency} busy={together.busy} onOpen={(kin) => onKin(kin, entry)} onCheckIn={(ids, skip) => together.go({ ids, skip })} onPhotos={(who) => photograph(who.map((k) => k.person_id), who.filter((k) => k.reason === "photo").map((k) => k.person_id))} />}
      {pictures && <TakePhotos people={pictures.of} onClose={() => { setPictures(undefined); reread(); }} onDone={(skip) => { setPictures(undefined); together.go({ ids: pictures.ids, skip }); }} />}
      <Facts rows={[
        ["Note", card.todos.some((t) => t.code === "note") && <>{card.todos.filter((t) => t.code === "note").map((t) => <span key={t.about_id} className="desk-note">{t.text} <TextButton disabled={done.busy} onClick={() => done.go(t.about_id!)}>Done</TextButton></span>)}</>],
        ["Club time", card.todos.find((t) => t.code === "clock")?.text],
        ["To sign", !papers && card.todos.some((t) => t.code === "sign") && <>{card.todos.filter((t) => t.code === "sign").map((t) => t.text).join(" ")} {settle.sign(false)}</>],
        ["To pay", debt && !owing && (debt.overdue_since ? `${sum}, due since ${past(debt.overdue_since)}` : sum)],
        ["Booked today", card.classes.length ? card.classes.map((c) => `${c.name}, ${clockOf(c.starts_local)}${c.state === "waiting" ? ", wait list" : ""}`).join("; ") : "Nothing"],
        ["From the desk", <>{card.loans.map((l) => <span key={l.id} className="desk-note">{l.item} <TextButton disabled={back.busy} onClick={() => back.go(l)}>Give back</TextButton></span>)}<TextButton onClick={() => setAsking("lend")}>Lend</TextButton></>],
        ["This month", !(isOver(reason) && !card.visits_this_month) && !brings && `${many(card.visits_this_month, "visit")}, ${many(card.guests_left, "guest")} left`],
        ["Phone", card.phone && phone(card.phone)],
        ...card.todos.filter((t) => ["pay_expired", "ending", "birthday", "no_guardian"].includes(t.code)).map((t): [string, ReactNode] => [t.code === "pay_expired" ? "Card" : t.code === "ending" ? "Ends soon" : t.code === "birthday" ? "Birthday" : "Guardian", inWords(t.text)]),
      ]} />
      <NextClasses club={club} card={card} most={4} onFresh={reread} />
      <LastEntries key={entry?.id} id={id} last={entry?.id} />
      <footer className="desk-more">
        <Key k={selling || others || later || (allowed && !entry) ? undefined : "Enter"} kind={inside && !(first && books) && !others ? "main" : undefined} onClick={onNext}>Next in line</Key>
        {debt && !owing && pays}
        {sells && !(refused && reason === "frozen") && !isOver(reason) && <Key k="F" onClick={() => onOpen("freeze")}>Freeze</Key>}
        {sells && !(refused && isOver(reason)) && joins}
        <Key k="G" onClick={() => onOpen("guest")}>Guest</Key>
        <Menu words="More" items={[
          { name: "Open the member page", to: `/members/${id}` }, { name: "Take a photo", do: () => onOpen("photo") }, { name: "Return items", do: () => onOpen("return") }, ...(files ? [{ name: "Add a file", do: file.pick }] : []),
          ...(changes ? [{ name: "Change plan", line: true, do: () => onOpen("plan") }, { name: "Add free days", do: () => onOpen("free") }, { name: "End the membership", do: () => onOpen("end") }] : []),
          ...(refused && !entry?.let_in ? [{ name: "Decline check-in", line: true, do: () => setAsking("out") }] : []),
        ]} />
      </footer>
      {file.field}
      {(asking === "in" || asking === "out") && (
        <Reasons
          title={asking === "in" ? `Check in ${card.first_name} anyway` : `Decline check-in for ${card.first_name}`} does={asking === "in" ? "Check in anyway" : "Decline check-in"} choices={asking === "in" ? letIn[reason] ?? ["Agreed with a manager", "Only today"] : notToday}
          busy={write.busy} error={write.error} onClose={() => { setAsking(undefined); write.clear(); }} onDo={(note) => write.go({ let_in: asking === "in", note })}
        >{asking === "in" && <p>{why}</p>}</Reasons>
      )}
      {asking === "photo" && (
        <Dialog title={declines} onClose={() => { setAsking(undefined); write.clear(); }}>
          <p>They can still come in. {!card.child ? "Check their ID" : card.age != null ? "Ask for their birth date" : "Ask a parent who they are"} at each visit instead.</p>
          {write.error && <Failed error={write.error} />}
          <footer><Button onClick={() => { setAsking(undefined); write.clear(); }}>Cancel</Button><Button kind="main" data-first busy={write.busy} onClick={() => write.go({ let_in: true, photo: "declined" })}>Save and check in</Button></footer>
        </Dialog>
      )}
      {asking === "lend" && (
        <Dialog title={`Lend to ${card.first_name}`} onClose={() => { setAsking(undefined); loan.clear(); }}>
          <form noValidate onSubmit={(e: FormEvent<HTMLFormElement>) => { e.preventDefault(); loan.go(String(new FormData(e.currentTarget).get("item") ?? "")); }}>
            <Field label="Item" name="item" placeholder="Lock 14" maxLength={80} autoComplete="off" error={loan.wrong("item")} />
            {loan.error && !loan.wrong("item") && <Failed error={loan.error} />}
            <footer><Button onClick={() => setAsking(undefined)}>Cancel</Button><Button type="submit" kind="main" busy={loan.busy}>Lend</Button></footer>
          </form>
        </Dialog>
      )}
    </article>
  );
}

/** Signing and paying at the desk. */
function useSettle(card: Card, club: Club, atDesk: Here, onPaid: () => void) {
  const open = useOpen(), [paying, setPaying] = useState<string>(), [sent, setSent] = useState<string>();
  const writes = useMay("documents.write");
  const link = useChange((body: { at_desk: boolean; send: boolean }, key) => ask(api.POST("/v1/people/{id}/sign-links", { params: { path: { id: card.person_id } }, headers: key, body: { ...body, address: window.location.origin, club_id: club.id } })), {
    done: (made, asked) => {
      if (asked.at_desk && made.url) { if (open()) window.location.assign(made.url); else toast(`Nothing was signed for ${card.first_name} ${card.last_name}.`); } else if (made.sent) setSent(made.signer);
    },
  });
  const unknown = Boolean(link.wrong("adult")), payer = card.payers.find((p) => p.person_id === paying);
  const here = () => link.go({ at_desk: true, send: false }), send = () => link.go({ at_desk: false, send: true });
  return {
    pay: setPaying,
    sign: (first: boolean) => writes && (first ? <><Key k="S" kind="main" busy={link.busy} onClick={here}>Sign here</Key><Key k="M" busy={link.busy} onClick={send}>Send by email</Key></> : <TextButton disabled={link.busy} onClick={here}>Sign here</TextButton>),
    told: link.error && !unknown ? <Failed error={link.error} /> : sent && <p role="status">Link sent to {sent}.</p>,
    dialogs: <>
      {unknown && <Say person={{ id: card.person_id, first_name: card.first_name, adult: false }} onClose={link.clear} />}
      {payer && <DeskPayment club={club} atDesk={atDesk} payer={payer} onClose={() => setPaying(undefined)} onPaid={() => { setPaying(undefined); onPaid(); }} />}
    </>,
  };
}

function GuestNow({ guest: g, answer, club, atDesk, selling, onNext, onDone, onClear }: Its & { guest: Schemas["Guest"] }) {
  const open = useOpen();
  const title = useRef<HTMLHeadingElement>(null);
  const { words } = useScreens(club.id).screens;
  const inside = answer.entry?.let_in, over = g.cancelled_at ?? (g.used_at && !answer.entry);
  const enter = useChange(async (_: null, key) => ask(api.POST("/v1/desk/entries", { headers: key, body: { club_id: club.id, point_id: await atDesk(), guest_pass_id: g.id, let_in: true } })), { done: (entry) => { onDone({ ...answer, entry }); toast(`${g.name} is checked in.`); } });
  const cancel = useChange((_: null, key) => ask(api.POST("/v1/desk/guests/{id}/cancel", { params: { path: { id: g.id } }, headers: key })), { fresh: ["guests"], done: () => { if (open()) onClear(); } });
  useEffect(() => { title.current?.focus(); }, [g.id]);
  return (
    <article className="desk-person" aria-label={g.name}>
      <AnswerBand
        key={`${answer.scan} ${answer.entry?.id}`} look={over ? "no" : "yes"} word={over ? say(words, "cannot") : inside ? say(words, "checked_in") : "Ready to check in"}
        why={g.cancelled_at ? "This guest pass was cancelled." : over ? `This guest pass was already used at ${clockThere(g.used_at!, club.time_zone)}.` : inside ? line(clockThere(answer.entry!.happened_at, club.time_zone), answer.words) : answer.words}
        face={<Face id={g.id} name={g.name} large />} who={<><h2 ref={title} tabIndex={-1}>{g.name}</h2><p>{g.host ? `Guest of ${g.host}` : "Guest"}</p></>}
      >
        {!inside && !over && <><Key k={selling ? undefined : "Enter"} kind="main" busy={enter.busy} onClick={() => enter.go(null)}>Check in</Key><Button onClick={() => cancel.go(null)}>Cancel the pass</Button></>}
      </AnswerBand>
      {(enter.error ?? cancel.error) && <Failed error={enter.error ?? cancel.error} />}
      <footer className="desk-more"><Key k={!selling && (inside || over) ? "Enter" : undefined} kind={inside ? "main" : undefined} onClick={onNext}>Next in line</Key></footer>
    </article>
  );
}

export function GuestDialog({ club, host: first, onClose, onDone }: { club: Club; host: Someone | null; onClose: () => void; onDone: (guest: Schemas["Guest"]) => void }) {
  const open = useOpen(), [host, setHost] = useState(first);
  const [extra, setExtra] = useState(false);
  const make = useChange((form: FormData, key) => {
    const get = (n: string) => String(form.get(n) ?? "").trim() || undefined;
    return ask(api.POST("/v1/desk/guests", { headers: key, body: { club_id: club.id, host_person_id: host?.id, name: get("name") ?? "", contact: get("contact"), extra_reason: get("extra_reason") } }));
  }, { fresh: ["guests"], done: (g) => { if (open()) onDone(g); else toast(`${g.name} is added as a guest.`); } });
  const submit = (e: FormEvent<HTMLFormElement>) => { e.preventDefault(); make.go(new FormData(e.currentTarget)); };
  const placed = ["name", "extra_reason"].some(make.wrong);
  return (
    <Dialog title="Add a guest" onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <Field label="Name" name="name" error={make.wrong("name")} autoComplete="off" />
        <PersonField label="Guest of" optional value={host} onChange={setHost} />
        <Field label="Email or phone" optional name="contact" autoComplete="off" />
        {(extra || !host || make.wrong("extra_reason")) ? <Field label="Reason for an extra guest" name="extra_reason" error={make.wrong("extra_reason")} hint="Required if no member is bringing them, or the member has no guest passes left this month." autoComplete="off" /> : <Tick label="This is an extra guest" checked={extra} onChange={(e) => setExtra(e.target.checked)} />}
        {make.error && !placed && <Failed error={make.error} />}
        <footer><Button onClick={onClose}>Cancel</Button><Button type="submit" kind="main" busy={make.busy}>Add guest</Button></footer>
      </form>
    </Dialog>
  );
}
