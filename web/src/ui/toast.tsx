import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useLocation } from "react-router";
import { IconButton } from "./button";
import { typing } from "./keys";

/** A member's page and one of the staff can stand side by side in the demo, and each says its own. */
type By = "staff" | "member";
type Said = { id: number; at: number; by: By; text: string; undo?: () => unknown; /** What the button says. */ name?: string; stays?: boolean };
let said: Said | undefined;
let last = 0;
const hearing = new Set<() => void>();
const tell = (next?: Said) => { said = next; for (const f of hearing) f(); };

/** Says that something was done, once it was. With `undo` it can be taken back, here or with the undo key. Errors are never said this way: they stand where the thing failed. */
export const toast = (text: string, undo?: () => unknown, by: By = "staff") => tell({ id: ++last, at: Date.now(), by, text, undo });

/** Says that only a part was taken back. It stays, with a button for the rest when that can be sent again. */
export const partly = (text: string, rest?: () => unknown) => tell({ id: ++last, at: Date.now(), by: "staff", text, undo: rest, name: "Undo the rest", stays: true });

/** Whether something is being said, that somebody may still want to read or undo. */
export const speaking = () => said !== undefined;

/** Is on the page from the start, so a screen reader hears each one. */
export function Toasts({ by = "staff" }: { by?: By }) {
  const now = useSyncExternalStore((f) => { hearing.add(f); return () => hearing.delete(f); }, () => (said?.by === by ? said : undefined));
  const { pathname } = useLocation();
  const [held, setHeld] = useState(false);
  const [busy, setBusy] = useState(false);
  const working = useRef(false);
  const id = now?.id, stays = now?.stays, undoable = Boolean(now?.undo);
  useEffect(() => { setHeld(false); }, [id]);
  useEffect(() => {
    if (id === undefined || held || busy || stays) return;
    const t = setTimeout(() => tell(), undoable ? 10_000 : 6_000);
    return () => clearTimeout(t);
  }, [id, held, busy, stays, undoable]);
  // What was said on the way to a page is for that page. With an undo it still has its few seconds.
  useEffect(() => {
    setHeld(false);
    if (said?.by === by && !said.undo && !said.stays && Date.now() - said.at > 1_000) tell();
  }, [pathname, by]);
  const undo = useCallback(async () => {
    const from = said;
    if (!from?.undo || working.current) return;
    working.current = true;
    setBusy(true);
    try {
      await from.undo();
      // The undo may have said something itself.
      if (said === from) tell({ id: ++last, at: Date.now(), by: from.by, text: "Undone." });
    } catch (e) {
      tell({ id: ++last, at: Date.now(), by: from.by, text: `That could not be undone. ${e instanceof Error ? e.message : ""}`, stays: true });
    } finally {
      working.current = false;
      setBusy(false);
    }
  }, []);
  useEffect(() => {
    if (!undoable) return;
    const press = (e: KeyboardEvent) => { if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key.toLowerCase() === "z" && !typing(e.target)) { e.preventDefault(); void undo(); } };
    window.addEventListener("keydown", press);
    return () => window.removeEventListener("keydown", press);
  }, [undoable, undo]);
  return (
    <div className={now ? "toast" : "toast none"} onMouseEnter={() => setHeld(true)} onMouseLeave={() => setHeld(false)} onFocus={() => setHeld(true)} onBlur={() => setHeld(false)}>
      <p role="status">{now?.text}</p>
      {now?.undo && <button type="button" aria-disabled={busy || undefined} onClick={undo}>{now.name ?? "Undo"}</button>}
      {now && <IconButton icon="close" label="Close this message" size={16} onClick={() => tell()} />}
    </div>
  );
}
