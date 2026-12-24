import { useEffect, useRef } from "react";

/** A scanner is a keyboard that leaves less time than this between two letters. A hand does not. */
const FAST = 35;
/** So long a letter waits for the one behind it, before it counts as a key somebody pressed. */
const ALONE = 80;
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
      if (text.length === 1 && now.current.live && press(text.toUpperCase())) return;
      if (!now.current.live || text.length > 1) now.current.onType(text);
    };
    const key = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey || e.isComposing) return;
      // A key held down is one press.
      if (e.repeat && !isField(e.target)) { e.preventDefault(); return; }
      const field = isField(e.target) ? e.target : null, quick = e.timeStamp - last < FAST;
      if (e.key.length === 1) {
        if (field) {
          if (!quick || at !== field) { run = ""; before = field.value; at = field; }
          run += e.key;
          last = e.timeStamp;
          return;
        }
        if (e.target instanceof HTMLSelectElement || (e.key === " " && !held)) return;
        e.preventDefault();
        held += e.key;
        clearTimeout(waits);
        waits = window.setTimeout(settle, ALONE);
        return;
      }
      if (e.key === "Enter") {
        const scanned = field ? (quick && at === field ? run : "") : held;
        run = "";
        if (scanned.length >= SCANNED) {
          clearTimeout(waits);
          held = "";
          e.preventDefault();
          e.stopPropagation();
          if (field) putBack(field, field === now.current.search() ? "" : before);
          now.current.onScan(scanned);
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
