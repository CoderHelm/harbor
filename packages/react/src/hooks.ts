import { type Harbor, HarborError, type Schemas, ask } from "@harborforclubs/client";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useInside } from "./provider.tsx";
import { type Answer, NOTHING } from "./store.ts";

/** An answer, and a way to ask again. The old data stays while the new comes. */
export type Asked<T> = Answer<T> & { reload: () => void };
/** Something that can be done. `run` gives back the answer, or null when it did not work and `error` says why. */
export type Doing<A extends unknown[], T> = { run: (...a: A) => Promise<T | null>; busy: boolean; error?: HarborError; clear: () => void };

function useAsked<T>(key: string | null, question: (h: Harbor) => Promise<T>): Asked<T> {
  const { store, harbor } = useInside();
  const latest = useRef(question);
  latest.current = question;
  const read = () => store.get(key) as Answer<T>;
  const answer = useSyncExternalStore(store.watch, read, read);
  const nothing = answer === NOTHING;
  useEffect(() => {
    if (key !== null) void store.load(key, () => latest.current(harbor));
    // `nothing` asks again after a sign-in or sign-out has cleared the store.
  }, [key, store, harbor, nothing]);
  const reload = useCallback(() => {
    if (key !== null) void store.load(key, () => latest.current(harbor), true);
  }, [key, store, harbor]);
  return { ...answer, reload };
}

function useDoing<A extends unknown[], T>(work: (h: Harbor, ...a: A) => Promise<T>, changes: string[] = []): Doing<A, T> {
  const { harbor, store } = useInside();
  const [state, set] = useState<{ busy: boolean; error?: HarborError }>({ busy: false });
  const running = useRef(false);
  const run = async (...a: A) => {
    // A second press while the first is on its way is the same press.
    if (running.current) return null;
    running.current = true;
    set({ busy: true });
    try {
      const done = await work(harbor, ...a);
      await store.again(...changes);
      set({ busy: false });
      return done;
    } catch (e) {
      set({ busy: false, error: e instanceof HarborError ? e : new HarborError({}) });
      return null;
    } finally {
      running.current = false;
    }
  };
  return { ...state, run, clear: () => set({ busy: false }) };
}

const listClubs = (h: Harbor) => ask(h.api.GET("/v1/public/clubs"));
const listPlans = (h: Harbor, club_id: string) => ask(h.api.GET("/v1/public/plans", { params: { query: { club_id } } }));
// Not from the browser's own copy, which would still show the places from before a booking.
const readSchedule = (h: Harbor, club_id: string, from?: string, to?: string) => ask(h.api.GET("/v1/public/schedule", { params: { query: { club_id, from, to } }, cache: "no-cache" }));

export const useClubs = () => useAsked("clubs", listClubs);

/** The club to show: the provider's, or the one chosen here, or the first. */
export function useClub(): { club?: Schemas["PublicClub"]; clubs: Schemas["PublicClub"][]; choose: (id: string) => void; fixed: boolean; error?: HarborError; reload: () => void } {
  const { clubId } = useInside();
  const [chosen, choose] = useState<string>();
  const { data: clubs = [], error, reload } = useClubs();
  const club = clubs.find((c) => c.id === (clubId ?? chosen)) ?? (clubId ? undefined : clubs[0]);
  return { club, clubs, choose, fixed: clubId !== undefined, error, reload };
}

/** The plans a club shows on its website. */
export const usePlans = (clubId: string | undefined) => useAsked(clubId ? `plans:${clubId}` : null, (h) => listPlans(h, clubId as string));

/** The timetable of a club, a week from today when no days are given. */
export const useSchedule = (clubId: string | undefined, days: { from?: string; to?: string } = {}) =>
  useAsked(clubId ? `schedule:${clubId}:${days.from ?? ""}:${days.to ?? ""}` : null, (h) => readSchedule(h, clubId as string, days.from, days.to));

/** Whether somebody is signed in. `ready` is false on the server and until the browser knows. */
export function useSignIn(): { ready: boolean; signedIn: boolean; error?: HarborError; signIn: (from?: string) => Promise<void>; signOut: () => Promise<void>; may: (scope: string) => boolean } {
  const { harbor, arriving, arrival } = useInside();
  const watch = useCallback((tell: () => void) => harbor.signIn.watch(tell), [harbor]);
  const signedIn = useSyncExternalStore(watch, () => harbor.signIn.signedIn, () => false);
  return {
    ready: !arriving,
    signedIn: !arriving && signedIn,
    error: arrival,
    signIn: async (from) => { await harbor.signIn.start(from ? { from } : {}); },
    signOut: () => harbor.signIn.signOut(),
    may: (scope) => harbor.signIn.scopes.includes(scope),
  };
}

/** A question only a signed in member can ask, when they agreed to it. */
function useMine<T>(name: string, scope: string, question: (h: Harbor) => Promise<T>): Asked<T> {
  const { signedIn, may } = useSignIn();
  return useAsked(signedIn && may(scope) ? `me:${name}` : null, question);
}

export const useMember = () => useMine("profile", "profile", (h) => ask(h.api.GET("/v1/me")));
export const useHousehold = () => useMine("household", "profile", (h) => ask(h.api.GET("/v1/me/household")));
export const useMemberships = () => useMine("memberships", "membership", (h) => ask(h.api.GET("/v1/me/memberships")));
export const useBalance = () => useMine("balance", "billing", (h) => ask(h.api.GET("/v1/me/balance")));
export const useDocuments = () => useMine("documents", "documents", (h) => ask(h.api.GET("/v1/me/documents")));
export const useMembershipOptions = (id: string | undefined) =>
  useMine(id ? `options:${id}` : "options", "membership", (h) => (id ? ask(h.api.GET("/v1/me/memberships/{id}/options", { params: { path: { id } } })) : Promise.resolve(undefined)));

/** Every booking ahead, up to 100. */
export const useBookings = () => useMine("bookings", "bookings", async (h) => (await ask(h.api.GET("/v1/me/bookings", { params: { query: { limit: 100 } } }))).bookings);
/** The newest receipts, `size` of them. */
export const useReceipts = (size = 5) => useMine(`receipts:${size}`, "billing", (h) => ask(h.api.GET("/v1/me/receipts", { params: { query: { limit: size } } })));

const BOOKED = ["me:bookings", "me:requests", "schedule:"];
/** Books a class: `book.run({ class_id })`. */
export const useBook = () => useDoing((h, body: Schemas["NewBookingAsk"]) => ask(h.api.POST("/v1/me/bookings", { body })), BOOKED);
export const useCancelBooking = () => useDoing((h, id: string) => ask(h.api.DELETE("/v1/me/bookings/{id}", { params: { path: { id } } })), BOOKED);

/** Whether the club still has to answer. A booking or a change then comes back as a request in place of the thing itself. */
export const isRequest = (made: object): made is Schemas["MyRequest"] => "what" in made && "asked_at" in made;

/** What the club has not answered yet, so a page that is opened again still shows it. */
export function useRequests() {
  const { signedIn, may } = useSignIn();
  const some = signedIn && (may("bookings") || may("membership"));
  return useAsked(some ? "me:requests" : null, (h) => ask(h.api.GET("/v1/me/requests", { cache: "no-store" })));
}

const LATE = 120_000;
/** Open for so long that the member should talk to the club. */
export const isLate = (r: Schemas["MyRequest"]) => r.state === "checking" && Date.now() - Date.parse(r.asked_at) > LATE;

/** Follows a request until it is `done` or `refused`: every 2 seconds in its first half minute, and every 10 seconds after that. */
export function useRequest(first: Schemas["MyRequest"] | undefined): Schemas["MyRequest"] | undefined {
  const { signedIn } = useSignIn();
  const { store } = useInside();
  const id = first?.id;
  const asked = useAsked(signedIn && id ? `me:request:${id}` : null, (h) => ask(h.api.GET("/v1/me/requests/{id}", { params: { path: { id: id as string } }, cache: "no-store" })));
  const now = asked.data ?? first;
  const { loading, reload } = asked;
  const open = now?.state === "checking";
  useEffect(() => {
    if (!open || loading) return;
    const wait = setTimeout(reload, Date.now() - Date.parse(now.asked_at) < 30_000 ? 2_000 : 10_000);
    return () => clearTimeout(wait);
  }, [open, loading, reload, now?.asked_at]);
  useEffect(() => {
    if (now && !open) void store.again(...(BOOKS.includes(now.what) ? BOOKED : MEMBERSHIP));
  }, [now?.id, open, store]);
  return now;
}
const BOOKS = ["book", "cancel_booking"];
const MEMBERSHIP = ["me:memberships", "me:options", "me:requests"];

/** What joining would cost, asked again when the question changes. */
export function useQuote(body: Schemas["JoinAsk"] | null) {
  return useMine(body ? `quote:${JSON.stringify(body)}` : "quote", "membership", (h) => (body ? ask(h.api.POST("/v1/me/memberships/quote", { body })) : Promise.resolve(undefined)));
}
export const useJoin = () => useDoing((h, body: Schemas["NewJoin"]) => ask(h.api.POST("/v1/me/memberships", { body })), ["me:"]);

/** Shows what a freeze or a cancellation would do. */
export const usePreviewChange = (id: string) => useDoing((h, body: Schemas["ChangeAsk"]) => ask(h.api.POST("/v1/me/memberships/{id}/changes/preview", { params: { path: { id } }, body })));
export const useChangeMembership = (id: string) =>
  useDoing((h, body: Schemas["AgreedChange"]) => ask(h.api.POST("/v1/me/memberships/{id}/changes", { params: { path: { id } }, body })), MEMBERSHIP);

export const useChangeMember = () =>
  useDoing((h, version: number, body: Schemas["MeChange"]) => ask(h.api.PATCH("/v1/me", { params: { header: { "If-Match": `"${version}"` } }, body })), ["me:profile"]);

/** The payment provider's own page. Send the member to its `url`. */
export const usePaymentPage = () => useDoing((h, body: Schemas["PaymentAsk"]) => ask(h.api.POST("/v1/me/payment-pages", { body })));
/** Harbor's own page for signing. Send the member to its `url`. */
export const useSignLink = () => useDoing((h, person_id: string) => ask(h.api.POST("/v1/me/sign-links", { body: { person_id } })));
