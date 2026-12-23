import type { Schemas } from "@harborforclubs/client";
import { useEffect, useRef, useState } from "react";
import { type Asked, useBalance, useChangeMember, useChangeMembership, useHousehold, useJoin, usePaymentPage, usePreviewChange, useQuote, useRequests, useSignIn } from "./hooks.ts";
import type { Writer } from "./format.ts";
import type { Words } from "./words.ts";
import { useCarried, useInside } from "./provider.ts";

/**
 * How something only a signed in member sees stands. `again` is a sign-in that was not given leave for it,
 * and `old` an answer that is still shown although asking again did not work.
 */
export type Standing = "loading" | "signed_out" | "again" | "problem" | "old" | "empty" | "ready";

export function useStanding(of: Asked<unknown>, scope: string, empty: boolean): Standing {
  const { ready, signedIn, may } = useSignIn();
  if (!ready) return "loading";
  if (!signedIn) return "signed_out";
  if (!may(scope)) return "again";
  if (of.data === undefined) return of.error ? "problem" : "loading";
  if (of.error) return "old";
  return empty ? "empty" : "ready";
}

/** Where to come back to after paying when nothing else is said: this page, or the app's own way back on a phone. */
function useHome(): () => string {
  const { harbor, host } = useInside();
  return () => host.here() || harbor.signIn.redirect || "";
}

/** Seconds between two looks at a balance that a payment should change. */
const LOOKS = [2, 3, 5, 8, 15, 30, 30, 60, 60];
const nameOf = (b: Schemas["Balance"]) => `${b.club_id}.${b.owes_minor}`;

/**
 * What is due, and the way to the payment provider's own page. Somebody who comes back from there is not
 * offered to pay the same again at once, since the club may hear of the payment a little later: `waiting`.
 */
export function useBill(returnUrl?: string) {
  const { go, host } = useInside();
  const home = useHome();
  const balance = useBalance();
  const page = usePaymentPage();
  const [carried, forget] = useCarried("hb_paid");
  const [left, setLeft] = useState<string | null>(null);
  const went = left ?? carried;
  const due = (balance.data ?? []).filter((b) => b.owes_minor !== 0).map((b) => ({ ...b, waiting: b.owes_minor > 0 && nameOf(b) === went }));
  const waiting = due.some((b) => b.waiting);
  const { reload } = balance;
  const looks = useRef(0);
  useEffect(() => {
    if (!waiting) return void (looks.current = 0);
    const wait = LOOKS[looks.current++];
    if (wait === undefined || balance.loading) return;
    const timer = setTimeout(reload, wait * 1000);
    return () => clearTimeout(timer);
  }, [waiting, balance.loading, reload]);

  async function open(club_id: string, purpose: "pay" | "store_method", what?: string) {
    from.current = what;
    const made = await page.run({ club_id, purpose, return_url: returnUrl ?? (what && host.carry("hb_paid", what)) ?? home() });
    if (made) leave(made.url);
  }
  const from = useRef<string | undefined>(undefined);
  const leave = (url: string) => {
    if (from.current) setLeft(from.current);
    go(url);
  };
  // When another system decides, the address of its page comes with its answer.
  const later = page.done?.pay_url;
  const leaving = useRef(leave);
  leaving.current = leave;
  useEffect(() => {
    if (later) leaving.current(later);
  }, [later]);
  return {
    ...balance, due, busy: page.busy, checking: page.checking !== undefined, failed: page.error,
    pay: (b: Schemas["Balance"]) => void open(b.club_id, "pay", nameOf(b)),
    /** The member says that they did not pay after all. */
    notPaid: () => (setLeft(null), forget()),
    changeMethod: (b: Schemas["Balance"]) => void open(b.club_id, "store_method"),
  };
}

export type JoinOptions = {
  /** Where to come back to after paying: a page of one of the app's origins. This page when left out. */
  returnUrl?: string;
  /** Called when somebody has joined, before they are sent to pay. */
  onJoined?: (joined: Schemas["JoinedPlan"]) => void;
};

/** Joining a plan: from which day, for whom, what it costs, and how it stands. */
export function useJoinForm(plan: Schemas["PublicPlan"], clubId: string, { returnUrl, onJoined }: JoinOptions = {}) {
  const { go, host } = useInside();
  const home = useHome();
  const { ready, signedIn, signIn, may } = useSignIn();
  const allowed = signedIn && may("membership");
  const children = (useHousehold().data ?? []).filter((c) => c.rights.includes("pay_for"));
  const [day, setDay] = useState("");
  const [who, setWho] = useState<string[]>([]);
  const ask = allowed ? { plan_id: plan.id, club_id: clubId, starts_on: day || undefined, children: who } : null;
  const quote = useQuote(ask);
  const join = useJoin();
  const [made, setMade] = useState<Schemas["JoinedPlan"]>();
  const starts = quote.data?.starts_on;

  async function submit() {
    if (!ask) return;
    const now = await join.run({ ...ask, return_url: returnUrl ?? home() });
    if (now) land(now);
  }
  function land(now: Schemas["JoinedPlan"]) {
    onJoined?.(now);
    if (now.pay_url) go(now.pay_url);
    else setMade(now);
  }
  // Another system has decided, and says where to pay only now.
  const { done } = join;
  const landing = useRef(land);
  landing.current = land;
  useEffect(() => {
    if (done) landing.current({ membership_id: done.result_id ?? "", starts_on: starts ?? "", state: "pending", pay_url: done.pay_url });
    // Once for each request, however often it is read again.
  }, [done?.id]);
  return {
    ready, allowed, quote, submit, made,
    /** To the sign-in page and back to this plan. */
    signIn: () => void signIn({ from: host.carry("hb_plan", plan.id), again: signedIn }),
    children: plan.people_covered > 1 ? children : [],
    day: day || (starts ?? ""), setDay, who,
    choose: (id: string) => setWho(who.includes(id) ? who.filter((x) => x !== id) : [...who, id]),
    busy: join.busy, checking: join.checking !== undefined, error: join.error,
  };
}

/** What a plan costs and asks, line by line. */
export const costs = (q: Schemas["JoinQuote"], words: Words, write: Writer): ([label: string, value: string] | false)[] => [
  [words.dueNow, write.money(q.due_now)],
  q.billing_cadence !== "once" && [words.after, words.price(write.money(q.then), words.cadence(q.billing_cadence))],
  [words.commitmentUntil, q.commitment_ends_on ? words.until(write.day(q.commitment_ends_on)) : words.noCommitment],
  [words.notices, words.notice(q.notice_days)],
  Boolean(q.cool_off_until) && [words.coolOff, words.coolOffUntil(write.day(q.cool_off_until as string))],
];

/** A freeze or a cancellation that says what it will do before it does it. `submit` first shows, and then does. */
export function useChange(id: string, body: Schemas["ChangeAsk"] | null) {
  const preview = usePreviewChange(id);
  const change = useChangeMembership(id);
  const [seen, setSeen] = useState<{ body: string; effect: Schemas["ChangeEffect"] }>();
  const now = JSON.stringify(body);
  const effect = seen?.body === now ? seen.effect : undefined;
  /** True once it is done. A change the club still has to check is not. */
  async function submit(): Promise<boolean> {
    if (!body) return false;
    if (effect) return (await change.run(body)) !== null;
    const made = await preview.run(body);
    if (made) setSeen({ body: now, effect: made });
    return false;
  }
  return { effect, submit, busy: preview.busy || change.busy, checking: change.checking !== undefined, done: change.done !== undefined, error: change.error ?? preview.error };
}

/** Whether a change of this membership is still being checked, also one that was asked for earlier or elsewhere. */
export const useIsChecked = (id: string) => useRequests().data?.some((r) => r.result_id === id && r.state === "checking") ?? false;

const FIELDS = ["preferred_name", "phone", "line1", "city", "postal_code"] as const;
export type ProfileField = (typeof FIELDS)[number];

/** The details a member can change alone. */
export function useProfileForm(me: Schemas["Me"], onDone: () => void) {
  const change = useChangeMember();
  const [values, setValues] = useState<Record<ProfileField, string>>(() => ({
    preferred_name: me.preferred_name ?? "", phone: me.phone ?? "", line1: me.address?.line1 ?? "", city: me.address?.city ?? "", postal_code: me.address?.postal_code ?? "",
  }));
  async function submit() {
    const { preferred_name, phone, ...home } = values;
    const address = Object.values(home).some(Boolean) ? { ...me.address, ...home } : undefined;
    if (await change.run(me.version, { preferred_name, phone, address })) onDone();
  }
  return { values, set: (field: ProfileField, value: string) => setValues((v) => ({ ...v, [field]: value })), submit, busy: change.busy, error: change.error };
}
