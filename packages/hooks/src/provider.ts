import { type Harbor, HarborError, type Schemas } from "@harborforclubs/client";
import { type ReactNode, createContext, createElement, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { listClubs } from "./ask.ts";
import { type Writer, directionOf, localeFor, writer } from "./format.ts";
import { type Host, page } from "./host.ts";
import { Store } from "./store.ts";
import { type Words, english } from "./words.ts";

export type Inside = {
  harbor: Harbor;
  store: Store;
  host: Host;
  clubId: string | undefined;
  locale: string;
  direction: "ltr" | "rtl";
  words: Words;
  write: Writer;
  /** What to tell somebody about a problem, in their language where the words have it. */
  tell: (error: HarborError) => string;
  /** Whether a return from the sign-in page is still being dealt with. */
  arriving: boolean;
  /** What went wrong with signing in, if anything did. */
  arrival: HarborError | undefined;
  go: (address: string) => void;
};

const Context = createContext<Inside | null>(null);

export type HarborProviderProps = {
  /** From `createHarbor`. Make it once, outside your components. */
  harbor: Harbor;
  /** The club to show. When left out, people choose among the clubs the app shows. */
  clubId?: string;
  /**
   * The language for dates, times and money, such as `en-GB`. A language alone, such as `en`, is written as in the club's country,
   * and so is English when left out. The same on the server and in the browser. It also says which way to read.
   */
  locale?: string;
  /** `true` for 6:00 PM and `false` for 18:00. The language and country decide when left out. */
  hour12?: boolean;
  /** Your own words for any of `english`. */
  words?: Partial<Words>;
  /** From `loadPublic` on the server, so the first page already has it. */
  initial?: Record<string, unknown>;
  /** How to go to another page of your site after a sign-in. A full load when left out. */
  navigate?: (address: string) => void;
  /** What a page and a phone do differently. The components bring the right one. */
  host?: Host;
  children?: ReactNode;
};

export const toProblem = (e: unknown) => (e instanceof HarborError ? e : new HarborError({}));

export function HarborProvider(props: HarborProviderProps) {
  const { harbor, clubId, hour12, words, initial, host = page, children } = props;
  const [store] = useState(() => new Store(initial));
  const [arriving, setArriving] = useState(true);
  const [arrival, setArrival] = useState<HarborError>();
  const go = useRef<(address: string) => void>(() => {});
  go.current = props.navigate ?? ((address) => void host.open(address));
  const landed = useRef<Harbor | null>(null);
  const read = () => store.get("clubs");
  const clubs = useSyncExternalStore(store.watch, read, read).data as Schemas["PublicClub"][] | undefined;
  const country = (clubs?.find((c) => c.id === clubId) ?? clubs?.[0])?.country;
  const locale = localeFor(props.locale, country);
  const needsClub = localeFor(props.locale, "US") !== props.locale;
  useEffect(() => {
    if (needsClub) void store.load("clubs", () => listClubs(harbor));
  }, [needsClub, harbor, store]);

  useEffect(() => {
    let visit = harbor.signIn.visit;
    return harbor.signIn.watch(() => {
      // New tokens for the same sign-in change nothing that is shown.
      if (visit !== harbor.signIn.visit) store.forgetMember();
      visit = harbor.signIn.visit;
    });
  }, [harbor, store]);
  useEffect(() => host.watch(() => host.online() && void store.wake()), [host, store]);
  useEffect(() => {
    // Once for each client. Strict mode runs effects twice and the code works once.
    if (landed.current === harbor) return;
    landed.current = harbor;
    const land = async () => {
      await (harbor.signIn as { ready?: () => Promise<void> }).ready?.();
      if (!host.arrives) return;
      const from = await harbor.signIn.finish();
      if (from && from !== window.location.href && new URL(from).origin === window.location.origin) go.current(from);
    };
    land()
      .catch((e: unknown) => setArrival(toProblem(e)))
      .finally(() => setArriving(false));
  }, [harbor, host]);

  const inside = useMemo<Inside>(() => {
    const all = { ...english, ...words };
    return {
      harbor, store, host, clubId, arriving, arrival, locale,
      direction: directionOf(locale),
      words: all,
      write: writer(locale, hour12),
      tell: (error) => all.problems[error.type] ?? error.detail,
      go: (address) => go.current(address),
    };
  }, [harbor, store, host, clubId, arriving, arrival, locale, hour12, words]);
  return createElement(Context.Provider, { value: inside }, children);
}

export function useInside(): Inside {
  const inside = useContext(Context);
  if (!inside) throw new Error("Put this inside <HarborProvider>.");
  return inside;
}

/** The client, for anything the hooks do not cover. */
export const useHarbor = (): Harbor => useInside().harbor;

/** Whether there is a network, as far as the browser or phone knows. */
export function useOnline(): boolean {
  const { host } = useInside();
  const watch = useCallback((tell: () => void) => host.watch(tell), [host]);
  return useSyncExternalStore(watch, () => host.online(), () => true);
}

/** Reads something the sign-in page carried back, after the first paint so server and browser agree. */
export function useCarried(name: string): [string | null, () => void] {
  const { host } = useInside();
  const [value, set] = useState<string | null>(null);
  useEffect(() => {
    const found = host.carried(name);
    if (found !== null) set(found);
  }, [name, host]);
  return [value, () => set(null)];
}
