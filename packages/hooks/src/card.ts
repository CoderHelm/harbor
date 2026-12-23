import { type HarborError, type Schemas, ask } from "@harborforclubs/client";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { type Drawing, drawBars, drawQr, entryCode, signerOf } from "./code.ts";
import { useMemberships, useSignIn } from "./hooks.ts";
import { toProblem, useInside, useOnline } from "./provider.ts";

type Pass = Schemas["Pass"];
type About = { name: string; covers: string[]; club: string };
/** What stays on the phone. `ahead` is how much Harbor's clock is before this one, in milliseconds. */
type Kept = { visit: string; pass: Pass; ahead: number; came: number; about: About[] };

/** How often a new code is made, and how often one that another system gave is asked for again. */
const NEW_CODE = 15_000;
const NEW_GIVEN = 60_000;

export type Card = {
  /**
   * `code`: there is one to show. `signed_out`: sign in first. `again`: this sign-in cannot make codes, so sign in once more.
   * `elsewhere`: another phone has the card, and `move` takes it. `ended`: it ran out without a network.
   * `none`: there is none for this person, and `why` says so. `problem`: `error` says what is wrong.
   */
  state: "loading" | "code" | "signed_out" | "again" | "elsewhere" | "ended" | "none" | "problem";
  drawing?: Drawing;
  drawn?: "qr" | "code128";
  /** The code as text, for a scanner of your own. */
  text?: string;
  /** The code may no longer be good, because the club's system could not be asked. It is from this time. */
  oldSince?: number;
  offline: boolean;
  why?: string;
  error?: HarborError;
  person?: { id: string; name: string; membership?: string; club?: string };
  /** The member and the children they may act for. */
  people: { id: string; name: string }[];
  choose: (id: string) => void;
  busy: boolean;
  move: () => void;
  reload: () => void;
};

/** The member's entry code, for them and their children. It goes on without a network. */
export function useCard(): Card {
  const { harbor, host, words, write } = useInside();
  const { ready, signedIn, may } = useSignIn();
  const online = useOnline();
  const name = `harbor.${harbor.key}.pass`;
  const keep = useMemo(() => host.keep(), [host]);
  const [kept, setKept] = useState<Kept | null>();
  const [error, setError] = useState<HarborError>();
  const [busy, setBusy] = useState(false);
  const [person, choose] = useState<string>();
  const [made, setMade] = useState<{ id: string; text: string } | "no_key">();
  const [now, setNow] = useState(() => Date.now());
  const visit = signedIn ? harbor.signIn.visit : null;
  const allowed = may("entry");
  const memberships = useMemberships().data;

  // What was kept is shown first, so a dead network costs no waiting.
  useEffect(() => {
    if (!ready) return;
    let gone = false;
    const read = async () => {
      const found = JSON.parse((await keep.getItem(name)) ?? "null") as Kept | null;
      if (gone) return;
      if (found && found.visit === visit) return setKept((now) => now ?? found);
      // Somebody else was signed in here, or nobody is any more.
      setKept(null);
      if (found) await keep.removeItem(name);
    };
    read().catch(() => !gone && setKept(null));
    return () => void (gone = true);
  }, [ready, visit, keep, name]);

  const asking = useRef(false);
  const get = useCallback(
    async (move: boolean) => {
      if (!visit || !allowed || asking.current) return;
      asking.current = true;
      setBusy(true);
      try {
        const pass = await ask(harbor.api.PUT("/v1/me/pass", { body: { move } }));
        const came = Date.now();
        if (harbor.signIn.visit !== visit) return;
        setError(undefined);
        setKept((old) => ({ visit, pass, ahead: Date.parse(pass.now) - came, came, about: old?.about ?? [] }));
      } catch (e) {
        const problem = toProblem(e);
        setError(problem);
        // Harbor says no, so what is kept opens nothing any more.
        if ([401, 403, 409].includes(problem.status)) {
          setKept(null);
          await keep.removeItem(name);
        }
      } finally {
        asking.current = false;
        setBusy(false);
      }
    },
    [harbor, visit, allowed, keep, name],
  );
  useEffect(() => {
    if (online) void get(false);
  }, [online, get]);

  // The plan and the club are kept with the pass, so the card is whole without a network.
  useEffect(() => {
    if (!memberships) return;
    const about = memberships.filter((m) => m.state !== "ended").map((m) => ({ name: m.plan, covers: m.covers, club: m.club }));
    setKept((old) => old && { ...old, about });
  }, [memberships, kept?.came]);
  useEffect(() => {
    if (kept) Promise.resolve(keep.setItem(name, JSON.stringify(kept))).catch(() => {});
  }, [kept, keep, name]);

  const people = kept?.pass.people ?? [];
  const who = people.find((one) => one.person_id === person) ?? people[0];
  const code = who?.code;
  const passId = code?.kind === "made" ? code.pass_id : undefined;
  const ahead = kept?.ahead ?? 0;
  useEffect(() => {
    if (!passId) return;
    let gone = false;
    const make = async () => {
      const signer = await signerOf(harbor);
      const text = signer && (await entryCode(signer, passId, Date.now() + ahead));
      if (gone) return;
      setNow(Date.now());
      setMade(text ? { id: passId, text } : "no_key");
    };
    const next = () => void make().catch((e: unknown) => !gone && setError(toProblem(e)));
    next();
    const timer = setInterval(next, NEW_CODE);
    // A phone that slept shows a code that is too old until a new one is made.
    const stop = host.watch(next);
    return () => {
      gone = true;
      clearInterval(timer);
      stop();
    };
  }, [harbor, host, passId, ahead]);

  const given = code?.kind === "given" ? code : undefined;
  const isGiven = given !== undefined;
  useEffect(() => {
    if (!isGiven || !online) return;
    const timer = setInterval(() => (setNow(Date.now()), void get(false)), NEW_GIVEN);
    return () => clearInterval(timer);
  }, [isGiven, online, get]);

  const text = given ? given.text : typeof made === "object" && made.id === passId ? made.text : undefined;
  const drawn = given?.drawn === "code128" ? "code128" : "qr";
  const drawing = useMemo(() => (text ? ((drawn === "code128" && drawBars(text)) || drawQr(text)) : undefined), [text, drawn]);
  const offline = !online || error?.type === "offline";
  const about = who && kept?.about.find((m) => m.covers.some((c) => who.name === c || who.name.startsWith(`${c} `)));
  const base: Omit<Card, "state"> = {
    offline, busy, error,
    people: people.map((one) => ({ id: one.person_id, name: one.name })),
    person: who && { id: who.person_id, name: who.name, membership: about?.name, club: about?.club },
    choose,
    move: () => void get(true),
    reload: () => void get(false),
  };
  const until = given ? given.good_until : kept?.pass.good_until;
  const ended = until ? Date.parse(until) <= now + ahead : false;

  const shows = signedIn && allowed && Boolean(text && drawing) && !ended && error?.type !== "pass_elsewhere";
  useEffect(() => (shows ? host.bright?.() : undefined), [shows, host]);

  if (!ready) return { ...base, state: "loading" };
  if (!signedIn) return { ...base, state: "signed_out" };
  if (!allowed) return { ...base, state: "again" };
  if (error?.type === "pass_elsewhere") return { ...base, state: "elsewhere" };
  if (!kept) return { ...base, state: error ? "problem" : "loading" };
  if (code?.kind === "none") return code.reason === "no_key" ? { ...base, state: "again" } : { ...base, state: "none", why: words.problems[code.reason] ?? code.detail };
  if (made === "no_key" && passId) return { ...base, state: "again" };
  if (ended) return offline || error ? { ...base, state: "ended" } : { ...base, state: "loading" };
  if (!text || !drawing) return { ...base, state: error ? "problem" : "loading" };
  const oldSince = given && offline && !given.good_until ? kept.came : undefined;
  return { ...base, state: "code", text, drawing, drawn: drawing.high === 1 ? "code128" : "qr", oldSince, why: oldSince ? words.mayBeOld(write.moment(oldSince)) : undefined };
}
