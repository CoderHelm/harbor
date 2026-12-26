import { type Harbor, HarborError } from "@harborforclubs/client";
import { type ReactNode, createContext, createElement, useContext, useEffect, useMemo, useRef, useState } from "react";
import { type Writer, writer } from "./format.ts";
import { type Parts, standard } from "./parts.tsx";
import { Store } from "./store.ts";
import { type Words, english } from "./words.ts";

/** The names of the parts, each with a class `hb-` and the name. */
export type PartName =
  | "root" | "button" | "main" | "finish" | "small" | "link" | "top" | "title" | "lead" | "days" | "day" | "day-on" | "day-name" | "day-number" | "week"
  | "table" | "head" | "row" | "cell" | "strong" | "quiet" | "action" | "panel" | "section" | "heading" | "links" | "facts" | "fact" | "columns" | "side" | "field"
  | "label" | "input" | "choice" | "problem" | "status" | "loading" | "empty" | "notice" | "form" | "buttons" | "list" | "below" | "hidden";

export type Look = {
  locale: string;
  words: Words;
  write: Writer;
  parts: Parts;
  /** The class and shadow part of an element, with any class of your own. */
  p: (...names: PartName[]) => { className: string; part: string };
};

export type Inside = Look & {
  harbor: Harbor;
  store: Store;
  clubId: string | undefined;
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
  /** The language for dates and money, such as `en-GB`. The same on the server and in the browser. */
  locale?: string;
  /** Whether hours run to 12. The language decides when left out. */
  hour12?: boolean;
  /** Your own words for any of `english`. */
  words?: Partial<Words>;
  /** Your own components in place of ours. */
  parts?: Partial<Parts>;
  /** Your own classes, added to the parts by name. */
  classNames?: Partial<Record<PartName, string>>;
  /** From `loadPublic` on the server, so the first page already has it. */
  initial?: Record<string, unknown>;
  /** How to go to another page of your site after a sign-in. A full load when left out. */
  navigate?: (address: string) => void;
  children?: ReactNode;
};

export function HarborProvider(props: HarborProviderProps) {
  const { harbor, clubId, locale = "en-US", hour12, words, parts, classNames, initial, children } = props;
  const [store] = useState(() => new Store(initial));
  const [arriving, setArriving] = useState(true);
  const [arrival, setArrival] = useState<HarborError>();
  const go = useRef<(address: string) => void>(() => {});
  go.current = props.navigate ?? ((address) => window.location.assign(address));
  const landed = useRef<Harbor | null>(null);

  useEffect(() => {
    let visit = harbor.signIn.visit;
    return harbor.signIn.watch(() => {
      // New tokens for the same sign-in change nothing that is shown.
      if (visit !== harbor.signIn.visit) store.forgetMember();
      visit = harbor.signIn.visit;
    });
  }, [harbor, store]);
  useEffect(() => {
    // Once for each client. Strict mode runs effects twice and the code works once.
    if (landed.current === harbor) return;
    landed.current = harbor;
    harbor.signIn
      .finish()
      .then((from) => {
        if (from && from !== window.location.href && new URL(from).origin === window.location.origin) go.current(from);
      })
      .catch((e: unknown) => setArrival(e instanceof HarborError ? e : new HarborError({})))
      .finally(() => setArriving(false));
  }, [harbor]);

  const inside = useMemo<Inside>(() => {
    const p: Look["p"] = (...names) => ({
      className: names.flatMap((n) => [n === "root" ? "hb" : `hb-${n}`, classNames?.[n]]).filter(Boolean).join(" "),
      part: names.join(" "),
    });
    return {
      harbor, store, clubId, arriving, arrival, locale, p,
      words: { ...english, ...words },
      write: writer(locale, hour12),
      parts: { ...standard, ...parts },
      go: (address) => go.current(address),
    };
  }, [harbor, store, clubId, arriving, arrival, locale, hour12, words, parts, classNames]);
  return createElement(Context.Provider, { value: inside }, children);
}

export function useInside(): Inside {
  const inside = useContext(Context);
  if (!inside) throw new Error("Put this inside <HarborProvider>.");
  return inside;
}

/** The client, for anything the hooks do not cover. */
export const useHarbor = (): Harbor => useInside().harbor;

/** The words, the way to write dates and money, and the classes, for your own components that should look like ours. */
export function useLook(): Look {
  const { locale, words, write, parts, p } = useInside();
  return { locale, words, write, parts, p };
}
