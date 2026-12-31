import type { Schemas } from "../../api";

export type Screens = Schemas["CheckInScreens"];
export type Words = Schemas["ScreenWords"];
/** Stands in the welcome where the name goes. */
export const NAME = "{first name}";

/** What is said where a club wrote nothing of its own. */
export const usual: Record<keyof Words, string> = {
  checked_in: "Checked in", not_yet: "Not checked in yet", cannot: "Can’t check in", again: "Scan again",
  waiting: "Scan your card or phone", welcome: `Welcome, ${NAME}`, see_desk: "Please see the front desk", see_desk_more: "", scan_again: "Scan again",
};
export const say = (words: Words, key: keyof Words) => words[key]?.trim() || usual[key];

/** The welcome in the pieces around the name. Without a name it reads on as if there had never been a place for one. */
export function welcome(words: Words, name?: string | null): [before: string, name: string, after: string] {
  const [before = "", after] = say(words, "welcome").split(NAME), known = name?.trim();
  if (after === undefined) return [before, "", ""];
  if (known) return [before, known, after];
  const start = before.replace(/[\s,;:]+$/, ""), rest = start ? after : after.replace(/^[\s,;:.!]+/, "").replace(/^./u, (c) => c.toUpperCase());
  return [`${start}${rest}`.trim() || "Welcome", "", ""];
}

export const plain: Screens = {
  words: { checked_in: null, not_yet: null, cannot: null, again: null, waiting: null, welcome: null, see_desk: null, see_desk_more: null, scan_again: null },
  logo: null, accent: "none", background: "dark", answers: "soft", photo: true, first_name: true, amount: true, no_photo: "ask", photo_years_child: 1, photo_years_adult: 5,
  sounds: { yes: "soft", no: "soft", again: "soft" },
};
