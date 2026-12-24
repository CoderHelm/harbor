import { useEffect, useRef } from "react";

/** A scanner is a keyboard that leaves less time than this between two letters. A hand does not. */
const FAST = 35;
/** So long a letter waits for the one behind it, before it counts as a key somebody pressed. */
const ALONE = 80;
/** A busy computer hears the letters of a scan late. A pause up to this long does not end one that has begun. */
const PAUSE = 500;
/** The shortest thing worth scanning. Fewer letters were typed by hand. */
const SCANNED = 4;

const isField = (e: EventTarget | null): e is HTMLInputElement | HTMLTextAreaElement =>
  e instanceof HTMLTextAreaElement || (e instanceof HTMLInputElement && !["radio", "checkbox", "button", "submit", "file"].includes(e.type));
const isPressed = (e: EventTarget | null) => e instanceof Element && Boolean(e.closest("button, a, input, select, textarea, [role=option]"));

/** Puts back what stood in a field before a scanner typed into it, in the way React hears. */
function putBack(field: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const of = field instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(of, "value")!.set!.call(field, value);
  field.dispatchEvent(new Event("input", { bubbles: true }));
}

/**
 * What a scanner sent, when its first letters came so late that they were taken for pressed keys. A code of a member says
 * where it begins, and a number is digits only. `all` are the letters that came without a longer pause, `sure` those that were fast.
 */
export function wholeScan(all: string, sure: string): string {
  const own = /HB1[A-Z0-9]+$/i.exec(all)?.[0], number = /^\d+$/.test(sure) ? /\d+$/.exec(all)?.[0] : undefined;
  return [own, number].find((s) => s !== undefined && s.length > sure.length && s.endsWith(sure)) ?? sure;
}

export type DeskKeys = {
  /** The field to search in, where a name is typed. */
  search: () => HTMLInputElement | null;
  /** Somebody is open, so a letter is one of the buttons that name it. */
  live: boolean;
  onScan: (text: string) => void;
  onType: (text: string) => void;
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
  useEffect(() => {
    let held = "", waits = 0;
    let run = "", last = -Infinity, before = "", at: EventTarget | null = null;
    // How many letters came as fast as from a scanner, and how many did not.
    let fast = 0, slow = 0;
    let lately = "";
    // Nothing was typed just before the first letter. It may be the first of a scan, and is not the last of a name.
    let fresh = false, entered = false;
    const scanning = () => (fast > 0 && fast >= 4 * slow) || (fresh && fast + slow === 0);
    /** Whether what comes now belongs to the letters before it. */
    const follows = (gap: number) => gap < FAST || (gap < PAUSE && scanning());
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
      // The rest of a scan that paused after its first letters is typed into the field, and belongs to them.
      const to = now.current.search();
      if (to && scanning()) { run = text; before = to.value; at = to; }
      if (text.length === 1 && now.current.live && press(text.toUpperCase())) return;
      if (!now.current.live || text.length > 1) now.current.onType(text);
    };
    const key = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey || e.isComposing) return;
      // A key held down is one press.
      if (e.repeat && !isField(e.target)) { e.preventDefault(); return; }
      const field = isField(e.target) ? e.target : null, gap = e.timeStamp - last;
      if (e.key.length === 1) {
        lately = gap < PAUSE ? lately + e.key : e.key;
        if (field) {
          // The focus came here in the middle of a scan. Its first letters were heard outside.
          if (held && scanning() && gap < PAUSE) { clearTimeout(waits); run = held; held = ""; before = field.value; at = field; }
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
        if (!held && run && isField(at) && scanning() && gap < PAUSE) { held = run; putBack(at, at === now.current.search() ? "" : before); }
        run = "";
        count(gap, held !== "");
        last = e.timeStamp;
        held += e.key;
        clearTimeout(waits);
        waits = window.setTimeout(settle, held.length >= SCANNED && scanning() ? PAUSE : ALONE);
        return;
      }
      if (e.key === "Enter") {
        entered = true;
        const goesOn = follows(gap), scanned = held ? held : run && goesOn && (at === field || scanning()) ? run : "", from = isField(at) ? at : null;
        const all = lately;
        run = lately = "";
        if (scanned.length >= SCANNED) {
          const typed = !held && from;
          clearTimeout(waits);
          held = "";
          e.preventDefault();
          e.stopPropagation();
          if (typed) putBack(typed, typed === now.current.search() ? "" : before);
          now.current.onScan(wholeScan(all, scanned));
          return;
        }
        if (held) { e.preventDefault(); clearTimeout(waits); settle(); return; }
        if (!isPressed(e.target) && !over() && press("Enter")) e.preventDefault();
        return;
      }
      if (e.key === "Escape" && !over() && !e.defaultPrevented) { e.preventDefault(); now.current.onEscape(); }
    };
    // Before anything else hears it, so that the Enter of a scanner reaches no button and no form.
    window.addEventListener("keydown", key, true);
    return () => { clearTimeout(waits); window.removeEventListener("keydown", key, true); };
  }, []);
}
