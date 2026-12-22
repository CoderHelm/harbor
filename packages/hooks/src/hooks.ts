import { type Harbor, HarborError, type Schemas, ask } from "@harborforclubs/client";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { toProblem, useInside } from "./provider.ts";
import { type Answer, NOTHING, type Told } from "./store.ts";

/** An answer, and a way to ask again. The old data stays while the new comes. */
export type Asked<T> = Answer<T> & { reload: () => void };
/**
 * Something that can be done. `run` gives back the answer. It gives null when that did not work and `error`
 * says why, and when nobody knows yet and `checking` holds the request. Then `done` or `error` follows by itself.
 */
export type Doing<A extends unknown[], T> = {
  run: (...a: A) => Promise<T | null>;
  busy: boolean;
  checking?: Schemas["MyRequest"];
  done?: Schemas["MyRequest"];
  error?: HarborError;
  clear: () => void;
};

type Reply<T> = { data?: T; error?: unknown; response: Response };

async function told<T>(reply: Promise<Reply<T>>): Promise<Told<T>> {
  const it = await reply;
  return { data: await ask(Promise.resolve(it)), asOf: it.response.headers.get("harbor-as-of") ?? undefined };
}
const nothing = Promise.resolve<Told<undefined>>({ data: undefined });

function useAsked<T>(key: string | null, question: (h: Harbor) => Promise<Told<T>>): Asked<T> {
  const { store, harbor } = useInside();
  const latest = useRef(question);
  latest.current = question;
  const read = () => store.get(key) as Answer<T>;
  const answer = useSyncExternalStore(store.watch, read, read);
  const none = answer === NOTHING;
  useEffect(() => {
    if (key !== null) void store.load(key, () => latest.current(harbor));
    // `none` asks again after a sign-in or sign-out has cleared the store.
  }, [key, store, harbor, none]);
  const reload = useCallback(() => {
    if (key !== null) void store.load(key, () => latest.current(harbor), true);
  }, [key, store, harbor]);
  return { ...answer, reload };
}

type Asking = Schemas["MyRequest"];

/** Seconds between two looks at a request nobody has decided. */
const LOOKS = [1, 2, 3, 5, 8, 15, 30];

/** One change that was not decided at once, asked about until it is. `changes` are the answers it alters. */
export function useRequest(id: string | undefined, changes: string[] = []): Asked<Asking | undefined> {
  const { store } = useInside();
  const one = useMine<Asking | undefined>(id ? `request:${id}` : null, null, (h) => (id ? told(h.api.GET("/v1/me/requests/{id}", { params: { path: { id } } })) : nothing));
  const looks = useRef({ id, n: 0 });
  const { reload, loading } = one;
  const state = one.data?.state;
  const after = changes.join(" ");
  useEffect(() => {
    if (!id || loading || (state && state !== "checking")) return;
    if (looks.current.id !== id) looks.current = { id, n: 0 };
    const wait = LOOKS[Math.min(looks.current.n++, LOOKS.length - 1)] as number;
    const timer = setTimeout(reload, wait * 1000);
    return () => clearTimeout(timer);
  }, [id, loading, state, reload]);
  useEffect(() => {
    if (state && state !== "checking" && after) void store.again(...after.split(" "));
  }, [state, after, store]);
  return one;
}

/** Everything the member asked for that nobody has decided yet. */
export const useRequests = (wanted = true) => useMine(wanted ? "requests" : null, null, (h) => told(h.api.GET("/v1/me/requests")));

export const refusalOf = (r: Asking | undefined): HarborError | undefined =>
  r?.state === "refused" ? new HarborError({ type: r.reason ?? "conflict", status: 409, detail: r.detail ?? undefined }) : undefined;

function useDoing<A extends unknown[], T>(work: (h: Harbor, ...a: A) => Promise<Reply<T>>, changes: string[] = []): Doing<A, Exclude<T, Asking>> {
  const { harbor, store } = useInside();
  const [state, set] = useState<{ busy: boolean; error?: HarborError; asked?: Asking }>({ busy: false });
  const running = useRef(false);
  const request = useRequest(state.asked?.id, changes).data ?? state.asked;
  const checking = request?.state === "checking" ? request : undefined;
  const run = async (...a: A) => {
    // A second press while the first is on its way, or being checked, is the same press.
    if (running.current || checking) return null;
    running.current = true;
    set({ busy: true });
    try {
      const reply = await work(harbor, ...a);
      const made = await ask(Promise.resolve(reply));
      const asked = reply.response.status === 202 ? (made as Asking) : undefined;
      await store.again(...changes);
      set({ busy: false, asked });
      return asked ? null : (made as Exclude<T, Asking>);
    } catch (e) {
      const error = toProblem(e);
      // Whoever refused knows something this page does not, such as that the class has filled up.
      if (error.status === 409) await store.again(...changes);
      set({ busy: false, error });
      return null;
    } finally {
      running.current = false;
    }
  };
  return { busy: state.busy, checking, done: request?.state === "done" ? request : undefined, error: state.error ?? refusalOf(request), run, clear: () => set({ busy: false }) };
}

const listClubs = (h: Harbor) => told(h.api.GET("/v1/public/clubs"));
const listPlans = (h: Harbor, club_id: string) => told(h.api.GET("/v1/public/plans", { params: { query: { club_id } } }));
// Not from the browser's own copy, which would still show the places from before a booking.
const readSchedule = (h: Harbor, club_id: string, from?: string, to?: string) => told(h.api.GET("/v1/public/schedule", { params: { query: { club_id, from, to } }, cache: "no-cache" }));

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
export function useSignIn(): { ready: boolean; signedIn: boolean; error?: HarborError; signIn: (options?: { from?: string; again?: boolean }) => Promise<boolean>; signOut: () => Promise<void>; may: (scope: string) => boolean } {
  const { harbor, arriving, arrival } = useInside();
  const watch = useCallback((tell: () => void) => harbor.signIn.watch(tell), [harbor]);
  const signedIn = useSyncExternalStore(watch, () => harbor.signIn.signedIn, () => false);
  return {
    ready: !arriving,
    signedIn: !arriving && signedIn,
    error: arrival,
    // True only in an app that waits for the sign-in page. In a browser the page goes away.
    signIn: async (options = {}) => ((await harbor.signIn.start(options)) as unknown) === true,
    signOut: () => harbor.signIn.signOut(),
    may: (scope) => harbor.signIn.scopes.includes(scope),
  };
}

/** A question only a signed in member can ask, when they agreed to it. */
function useMine<T>(name: string | null, scope: string | null, question: (h: Harbor) => Promise<Told<T>>): Asked<T> {
  const { signedIn, may } = useSignIn();
  return useAsked(signedIn && name !== null && (scope === null || may(scope)) ? `me:${name}` : null, question);
}

export const useMember = () => useMine("profile", "profile", (h) => told(h.api.GET("/v1/me")));
export const useHousehold = () => useMine("household", "profile", (h) => told(h.api.GET("/v1/me/household")));
export const useMemberships = () => useMine("memberships", "membership", (h) => told(h.api.GET("/v1/me/memberships")));
export const useBalance = () => useMine("balance", "billing", (h) => told(h.api.GET("/v1/me/balance")));
export const useDocuments = () => useMine("documents", "documents", (h) => told(h.api.GET("/v1/me/documents")));
export const useMembershipOptions = (id: string | undefined) =>
  useMine(id ? `options:${id}` : "options", "membership", (h) => (id ? told(h.api.GET("/v1/me/memberships/{id}/options", { params: { path: { id } } })) : nothing));

/** Every booking ahead, up to 100. */
export const useBookings = () => useMine("bookings", "bookings", async (h) => {
    const { data, asOf } = await told(h.api.GET("/v1/me/bookings", { params: { query: { limit: 100 } } }));
    return { data: data.bookings, asOf };
  });
/** The newest receipts, `size` of them. */
export const useReceipts = (size = 5) => useMine(`receipts:${size}`, "billing", (h) => told(h.api.GET("/v1/me/receipts", { params: { query: { limit: size } } })));

/** What a booking changes: the member's own, and the places left. */
export const BOOKED = ["me:bookings", "schedule:"];
/** Books a class: `book.run({ class_id })`. */
export const useBook = () => useDoing((h, body: Schemas["NewBookingAsk"]) => h.api.POST("/v1/me/bookings", { body }), BOOKED);
export const useCancelBooking = () => useDoing((h, id: string) => h.api.DELETE("/v1/me/bookings/{id}", { params: { path: { id } } }), BOOKED);

/** What joining would cost, asked again when the question changes. */
export function useQuote(body: Schemas["JoinAsk"] | null) {
  return useMine(body ? `quote:${JSON.stringify(body)}` : "quote", "membership", (h) => (body ? told(h.api.POST("/v1/me/memberships/quote", { body })) : nothing));
}
export const useJoin = () => useDoing((h, body: Schemas["NewJoin"]) => h.api.POST("/v1/me/memberships", { body }), ["me:"]);

/** Shows what a freeze or a cancellation would do. */
export const usePreviewChange = (id: string) => useDoing((h, body: Schemas["ChangeAsk"]) => h.api.POST("/v1/me/memberships/{id}/changes/preview", { params: { path: { id } }, body }));
export const useChangeMembership = (id: string) =>
  useDoing((h, body: Schemas["ChangeAsk"]) => h.api.POST("/v1/me/memberships/{id}/changes", { params: { path: { id } }, body }), ["me:memberships", "me:options"]);

export const useChangeMember = () =>
  useDoing((h, version: number, body: Schemas["MeChange"]) => h.api.PATCH("/v1/me", { params: { header: { "If-Match": `"${version}"` } }, body }), ["me:profile"]);

/** The payment provider's own page. Send the member to its `url`. */
export const usePaymentPage = () => useDoing((h, body: Schemas["PaymentAsk"]) => h.api.POST("/v1/me/payment-pages", { body }));
/** Harbor's own page for signing. Send the member to its `url`. */
export const useSignLink = () => useDoing((h, person_id: string) => h.api.POST("/v1/me/sign-links", { body: { person_id } }));
