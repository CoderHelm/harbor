import { useEffect, useRef, useState } from "react";
import { Tick } from "./field";
import { Dialog } from "./dialog";

export type Key = { key: string; says: string; run: (e: KeyboardEvent) => void };
const OFF = "harbor-letters-off";
const held = new Set<{ current: Key[] }>();

/** Keys of one letter for the page that is open. They sleep while somebody types or something lies on top. */
export function useKeys(keys: Key[]) {
  const now = useRef(keys);
  now.current = keys;
  useEffect(() => { held.add(now); return () => { held.delete(now); }; }, []);
}

const TYPING = "input:not([type=checkbox], [type=radio]), textarea, select, [contenteditable]";
export const typing = (at: EventTarget | null) => at instanceof Element && at.closest(TYPING) !== null;

/** Listens for the letters, and shows them all when somebody presses the question mark. */
export function Keys() {
  const [shown, setShown] = useState<Key[]>();
  const [on, setOn] = useState(() => localStorage.getItem(OFF) === null);
  useKeys([{ key: "?", says: "Show keyboard shortcuts", run: () => setShown([...held].flatMap((k) => k.current)) }]);
  useEffect(() => {
    const press = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || typing(e.target) || document.querySelector("dialog[open], [popover]:popover-open")) return;
      const key = [...held].flatMap((k) => k.current).findLast((k) => k.key === e.key);
      if (!key || (!on && key.key !== "?")) return;
      e.preventDefault();
      key.run(e);
    };
    window.addEventListener("keydown", press);
    return () => window.removeEventListener("keydown", press);
  }, [on]);
  const turn = (next: boolean) => { if (next) localStorage.removeItem(OFF); else localStorage.setItem(OFF, "yes"); setOn(next); };
  return shown && (
    <Dialog title="Keyboard shortcuts" onClose={() => setShown(undefined)}>
      <dl className="keys">
        <div><dt>Search everything</dt><dd><kbd>{command} K</kbd></dd></div>
        {shown.map((k) => <div key={k.key}><dt>{k.says}</dt><dd><kbd>{k.key}</kbd></dd></div>)}
      </dl>
      <Tick label="Use one letter shortcuts" checked={on} onChange={(e) => turn(e.target.checked)} />
    </Dialog>
  );
}

export const command = /Mac|iPhone|iPad/.test(navigator.userAgent) ? "⌘" : "Ctrl";
