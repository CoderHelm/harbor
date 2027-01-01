import { useLayoutEffect, useRef } from "react";

/** A scanner is a keyboard that leaves less time than this between two letters. A hand does not. */
const FAST = 35;
/** So long a letter waits for the one behind it, before it counts as a key somebody pressed. */
const ALONE = 80;
/** A busy computer hears the letters of a scan late. A pause up to this long does not end one that has begun. */
const PAUSE = 500;
/** A code of Harbor says where it begins, and of some cards the length is known, so the rest of those can take much longer. */
const REST = 5_000;
/** Where nothing can be typed by hand, a scan that has begun goes on after a longer pause too, so that no number loses its beginning. */
const ONLY_SCANS = 2_000;
/** The shortest thing worth scanning. Fewer letters were typed by hand. */
const SCANNED = 4;
/** Nobody types a code of Harbor this long, so its letters may come at any speed. */
const OWN = /HB1[A-Z2-7]{37,}$/i;

const isField = (e: EventTarget | null): e is HTMLInputElement | HTMLTextAreaElement =>
  e instanceof HTMLTextAreaElement || (e instanceof HTMLInputElement && !["radio", "checkbox", "button", "submit", "file"].includes(e.type));
const isPressed = (e: EventTarget | null) => e instanceof Element && Boolean(e.closest("button, a, input, select, textarea, [role=option]"));

/** Writes into a field in the way React hears, so that the field and the page never differ when the next key comes. */
export function putBack(field: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const of = field instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(of, "value")!.set!.call(field, value);
  field.dispatchEvent(new Event("input", { bubbles: true }));
}

/**
 * What a scanner sent, when its first letters came so late that they were taken for pressed keys. A code of a member says
 * where it begins, and a number is digits only. `all` are the letters that came without a longer pause, `sure` those that were fast.
 */
export function wholeScan(all: string, sure: string): string {
  // No other letter of a code is a 1, so this is the last one that began.
  const own = /HB1[A-Z2-7]+$/i.exec(all)?.[0], number = /^\d+$/.test(sure) ? /\d+$/.exec(all)?.[0] : undefined;
  if (own && (own.endsWith(sure) || sure.endsWith(own))) return own;
  return number !== undefined && number.length > sure.length ? number : sure;
}

export type DeskKeys = {
  /** The field to search in, where a name is typed. On a page without one every letter comes from a scanner. */
  search: () => HTMLInputElement | null;
  /** Somebody is open, so a letter is one of the buttons that name it. */
  live: boolean;
  /** How many letters and digits a card of this club has, when the club said so. */
  lengths?: number[];
  onScan: (text: string) => void;
  onType?: (text: string) => void;
  /** Enter ended what stands in the search, while the focus was elsewhere. */
  onEnter?: (text: string) => void;
  onEscape: () => void;
};

/**
 * The keys of the desk. A code can be scanned at any moment and wherever the focus is, and never presses anything:
 * the letters of a scan come faster than a hand, so a letter counts as pressed only once nothing followed it.
 * A button names its key in `data-key`. Enter outside of a field presses the one that names Enter.
 */
export function useDeskKeys(its: DeskKeys) {
  const now = useRef(its);
  now.current = its;
  // From the first moment the page is seen, a scan counts.
  useLayoutEffect(() => {
    let held = "", waits = 0;
    let run = "", last = -Infinity, before = "", at: EventTarget | null = null;
    // How many letters came as fast as from a scanner, and how many did not.
    let fast = 0, slow = 0;
    let lately = "";
    // Nothing was typed just before the first letter. It may be the first of a scan, and is not the last of a name.
    let fresh = false, entered = false;
    // Whatever number stands in the search since the last Enter was answered. The next letter begins another.
    let answered = false;
    const ours = (text: string) => /^HB1/i.test(text);
    const partOfCard = (text: string) => { const l = now.current.lengths ?? []; return text.length >= SCANNED && /\d/.test(text) && !l.includes(text.length) && l.some((n) => n > text.length); };
    const longest = (text: string) => (ours(text) || partOfCard(text) ? REST : PAUSE);
    const scanning = () => ours(held || run) || (fast > 0 && fast >= 4 * slow) || (fresh && fast + slow === 0);
    /** Whether what comes now belongs to the letters before it. */
    const follows = (gap: number) => gap < FAST || (gap < longest(held || run) && scanning());
    const count = (gap: number, goesOn: boolean) => { if (!goesOn) { fast = slow = 0; fresh = entered || gap >= PAUSE; } else if (gap < FAST) fast++; else slow++; entered = false; };
    const over = () => document.querySelector("dialog[open], [popover]:popover-open") !== null;
    const press = (key: string) => {
      const button = [...document.querySelectorAll<HTMLButtonElement>(`.desk [data-key="${key}"]`)].find((b) => b.offsetParent !== null && !b.disabled);
      button?.click();
      return button !== undefined;
    };
    const settle = () => {
      const text = held;
      held = "";
      if (!text || over()) return;
      const to = now.current.search();
      if (to) begin(to);
      // The rest of a scan that paused after its first letters is typed into the field, and belongs to them.
      if (to && scanning()) { run = text; before = to.value; at = to; }
      // A digit, or what follows letters in the search, is no button.
      const button = now.current.live && !to?.value && !/\d/.test(text);
      if (text.length === 1 && button && press(text.toUpperCase())) return;
      if (!button || text.length > 1) now.current.onType?.(text);
    };
    const begin = (to: HTMLInputElement) => { if (answered && /\d/.test(to.value)) putBack(to, ""); answered = false; };
    const key = (e: KeyboardEvent) => {
      // In the demo a member's phone can stand beside the desk. What is pressed there is not for the desk.
      if (e.target instanceof Element && e.target.closest(".m-phone")) return;
      if (e.metaKey || e.ctrlKey || e.altKey || e.isComposing) { answered = false; return; }
      // A key held down is one press.
      if (e.repeat && !isField(e.target)) { e.preventDefault(); return; }
      const field = isField(e.target) ? e.target : null, gap = e.timeStamp - last;
      if (e.key.length === 1) {
        lately = gap < (/H(B(1[A-Z2-7]*)?)?$/i.test(lately) ? REST : PAUSE) ? lately + e.key : e.key;
        if (field) {
          if (field === now.current.search() && !held) begin(field as HTMLInputElement);
          // The focus came here in the middle of a scan. Its first letters were heard outside.
          if (held && scanning() && gap < longest(held)) { clearTimeout(waits); run = held; held = ""; before = field.value; at = field; }
          const goesOn = at === field && run !== "" && follows(gap);
          if (!goesOn) { run = ""; before = field.value; at = field; }
          count(gap, goesOn);
          run += e.key;
          last = e.timeStamp;
          return;
        }
        if (e.target instanceof HTMLSelectElement || (e.key === " " && !held)) return;
        e.preventDefault();
        // The focus left a field in the middle of a scan, as when somebody's card opens. The letters go with it.
        if (!held && run && isField(at) && scanning() && gap < longest(run)) { held = run; putBack(at, at === now.current.search() ? "" : before); }
        run = "";
        if (!now.current.search() && gap >= Math.max(longest(held), ONLY_SCANS)) held = "";
        count(gap, held !== "");
        last = e.timeStamp;
        held += e.key;
        clearTimeout(waits);
        if (now.current.search()) waits = window.setTimeout(settle, (ours(held) || held.length >= SCANNED) && scanning() ? longest(held) : ALONE);
        return;
      }
      if (e.key === "Enter") {
        entered = true;
        const all = lately, goesOn = follows(gap), whole = held || (run && goesOn && (at === field || scanning()) ? run : ""), from = isField(at) ? at : null;
        const slowly = !held && from && gap < REST ? OWN.exec(all)?.[0] : undefined, scanned = whole.length >= SCANNED ? whole : (slowly ?? whole);
        // Each slow letter was taken for one of a word, so what stood there is what is before the first of them.
        if (from && slowly && from.value.endsWith(slowly)) before = from.value.slice(0, -slowly.length);
        run = lately = "";
        const to = now.current.search(), stood = to && !(answered && /\d/.test(to.value)) ? to.value : "";
        answered = true;
        if (scanned.length >= SCANNED || (!to && /\d/.test(held))) {
          const typed = !held && from;
          clearTimeout(waits);
          held = "";
          e.preventDefault();
          e.stopPropagation();
          if (typed) putBack(typed, typed === now.current.search() ? "" : before);
          // Its beginning may stand in the search, from before a longer pause or before the focus left. The club says how long a whole card is.
          const code = wholeScan(all, scanned), number = /\d+$/.exec(stood)?.[0] ?? "", joined = typed && typed === to ? number : number + code;
          now.current.onScan(partOfCard(code) && now.current.lengths!.includes(joined.length) ? joined : code);
          return;
        }
        // The focus went elsewhere while a slow scanner typed, as when the card of the one before opens. What was typed until then and what came since are one.
        if (to && all && gap < REST && !over() && (held || field !== to) && (!field || field === to) && (stood || /\d/.test(held))) {
          e.preventDefault();
          e.stopPropagation();
          clearTimeout(waits);
          if (held) putBack(to, stood + held);
          held = "";
          now.current.onEnter?.(to.value);
          return;
        }
        if (held) { e.preventDefault(); clearTimeout(waits); settle(); run = ""; return; }
        if (!isPressed(e.target) && !over() && press("Enter")) e.preventDefault();
        return;
      }
      if (e.key !== "Shift") answered = false;
      if (e.key === "Tab" || e.key.startsWith("Arrow")) lately = "";
      if (e.key === "Escape" && !over() && !e.defaultPrevented) { e.preventDefault(); now.current.onEscape(); }
    };
    // Before anything else hears it, so that the Enter of a scanner reaches no button and no form.
    window.addEventListener("keydown", key, true);
    return () => { clearTimeout(waits); window.removeEventListener("keydown", key, true); };
  }, []);
}
