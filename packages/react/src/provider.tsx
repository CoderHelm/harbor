import { type Inside, type HarborProviderProps as Shared, type Theme, type Words, type Writer, HarborProvider as Base, page, useInside as useBase } from "@harborforclubs/hooks";
import { createContext, createElement, useContext, useMemo } from "react";
import { type Parts, standard } from "./parts.tsx";

/** The names of the parts, each with a class `hb-` and the name. */
export type PartName =
  | "root" | "button" | "main" | "finish" | "small" | "link" | "top" | "title" | "lead" | "days" | "day" | "day-on" | "day-name" | "day-number" | "week"
  | "table" | "head" | "row" | "cell" | "cell-room" | "strong" | "quiet" | "action" | "panel" | "section" | "heading" | "links" | "facts" | "fact" | "columns" | "side" | "field"
  | "label" | "input" | "choice" | "problem" | "status" | "loading" | "empty" | "notice" | "form" | "buttons" | "list" | "below" | "hidden" | "age" | "card" | "code" | "people" | "method" | "about";

export type Look = {
  locale: string;
  /** Which way the language is read. */
  direction: "ltr" | "rtl";
  words: Words;
  write: Writer;
  parts: Parts;
  /** The class and shadow part of an element, with any class of your own. */
  p: (...names: PartName[]) => { className: string; part: string };
};

type Drawn = Pick<Look, "parts" | "p"> & { theme: Theme };
const Context = createContext<Drawn | null>(null);

export type HarborProviderProps = Omit<Shared, "host"> & {
  /** `light` when left out, `dark`, or `auto` for what the computer or phone is set to. Or colors of your own. */
  theme?: "light" | "dark" | "auto" | Theme;
  /** Your own components in place of ours. */
  parts?: Partial<Parts>;
  /** Your own classes, added to the parts by name. */
  classNames?: Partial<Record<PartName, string>>;
};

export function HarborProvider({ theme = "light", parts, classNames, children, ...shared }: HarborProviderProps) {
  const drawn = useMemo<Drawn>(() => {
    const p: Look["p"] = (...names) => ({
      className: names.flatMap((n) => [n === "root" ? "hb" : `hb-${n}`, classNames?.[n]]).filter(Boolean).join(" "),
      part: names.join(" "),
    });
    return { p, parts: { ...standard, ...parts }, theme: typeof theme === "string" ? { mode: theme } : theme };
  }, [parts, classNames, theme]);
  return createElement(Base, { ...shared, host: page }, createElement(Context.Provider, { value: drawn }, children));
}

export function useInside(): Inside & Drawn {
  const inside = useBase();
  const drawn = useContext(Context);
  if (!drawn) throw new Error("Put this inside the <HarborProvider> of @harborforclubs/react.");
  return useMemo(() => ({ ...inside, ...drawn }), [inside, drawn]);
}

/** The words, the way to write dates and money, and the classes, for your own components that should look like ours. */
export function useLook(): Look {
  const { locale, direction, words, write, parts, p } = useInside();
  return { locale, direction, words, write, parts, p };
}
