import { type Colors, type Inside, type HarborProviderProps as Shared, type Theme, type Words, type Writer, HarborProvider as Base, dark, light, useInside as useBase } from "@harborforclubs/hooks";
import { createContext, useContext, useMemo } from "react";
import { type StyleProp, type TextStyle, type ViewStyle, useColorScheme } from "react-native";
import { phone } from "./host.ts";
import { type Parts, standard } from "./parts.tsx";

/** The parts you can give a style of your own. The names are those of `@harborforclubs/react`. */
export type PartName =
  | "root" | "button" | "main" | "finish" | "small" | "link" | "top" | "title" | "lead" | "days" | "day" | "day-on" | "day-name" | "day-number" | "week"
  | "row" | "cell" | "strong" | "quiet" | "action" | "below" | "panel" | "buttons" | "problem" | "status" | "loading" | "empty" | "age" | "card" | "code" | "people"
  | "section" | "heading" | "facts" | "fact" | "field" | "label" | "input" | "notice" | "list" | "method" | "about";

export type PartStyle = ViewStyle & TextStyle;
export type Styles = Partial<Record<PartName, PartStyle>>;

export type Look = {
  locale: string;
  /** Which way the language is read. */
  direction: "ltr" | "rtl";
  words: Words;
  write: Writer;
  parts: Parts;
  /** The colors now, light or dark. */
  colors: Colors;
  theme: Theme;
  /** Your own style of a part, to put after ours. */
  own: (name: PartName) => StyleProp<PartStyle>;
};

const Context = createContext<Pick<Look, "parts" | "colors" | "theme" | "own"> | null>(null);

export type HarborProviderProps = Omit<Shared, "initial"> & {
  /** `light` when left out, `dark`, or `auto` for what the phone is set to. Or colors of your own. */
  theme?: "light" | "dark" | "auto" | Theme;
  /** Your own components in place of ours. */
  parts?: Partial<Parts>;
  /** Your own styles, added to the parts by name. */
  styles?: Styles;
};

export function HarborProvider({ theme = "light", parts, styles, children, host = phone, ...shared }: HarborProviderProps) {
  const scheme = useColorScheme();
  const drawn = useMemo(() => {
    const said: Theme = typeof theme === "string" ? { mode: theme } : theme;
    const isDark = said.mode === "dark" || (said.mode === "auto" && scheme === "dark");
    const given = Object.fromEntries(Object.entries((isDark ? said.dark : said) ?? {}).filter(([name, value]) => name in light && value !== undefined));
    return {
      parts: { ...standard, ...parts },
      colors: { ...(isDark ? dark : light), ...given } as Colors,
      theme: said,
      own: (name: PartName) => styles?.[name],
    };
  }, [theme, scheme, parts, styles]);
  return (
    <Base {...shared} host={host}>
      <Context.Provider value={drawn}>{children}</Context.Provider>
    </Base>
  );
}

export function useInside(): Inside & Look {
  const inside = useBase();
  const drawn = useContext(Context);
  if (!drawn) throw new Error("Put this inside the <HarborProvider> of @harborforclubs/react-native.");
  return useMemo(() => ({ ...inside, ...drawn }), [inside, drawn]);
}

/** The words, dates, money and colors, for your own components that should look like ours. */
export function useLook(): Look {
  const { locale, direction, words, write, parts, colors, theme, own } = useInside();
  return { locale, direction, words, write, parts, colors, theme, own };
}
