import { type RefObject, useEffect, useState } from "react";
import { clock, clockOf, endOf, type Session } from "../plan";
import { coachOf, type Kinds, wrongWith } from "./block";

/** Everything about the class under the pointer or in focus. A screen reader has the same words on the class itself. */
export function Hint({ root, byId, kinds }: { root: RefObject<HTMLElement | null>; byId: (id: string) => Session | undefined; kinds: Kinds }) {
  const [on, setOn] = useState<{ id: string; at: DOMRect }>();
  useEffect(() => {
    const el = root.current!;
    let wait = 0;
    const of = (t: EventTarget | null) => (t as HTMLElement | null)?.closest?.<HTMLElement>(".cal-block[data-id], .cal-entry[data-id], .cal-bar[data-id]") ?? null;
    const show = (b: HTMLElement) => setOn({ id: b.dataset.id!, at: b.getBoundingClientRect() }), hide = () => { clearTimeout(wait); setOn(undefined); };
    const over = (e: PointerEvent) => { const b = of(e.target); if (b && b === of(e.relatedTarget)) return; clearTimeout(wait); if (b && e.pointerType === "mouse" && !e.buttons) wait = window.setTimeout(() => show(b), 300); else setOn(undefined); };
    const focus = (e: FocusEvent) => { const b = of(e.target); if (b?.matches(":focus-visible")) show(b); };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape" || e.key === "m") hide(); };
    el.addEventListener("pointerover", over); el.addEventListener("pointerleave", hide); el.addEventListener("pointerdown", hide); el.addEventListener("focusin", focus); el.addEventListener("focusout", hide); el.addEventListener("scroll", hide, true); el.addEventListener("keydown", key);
    return () => { clearTimeout(wait); el.removeEventListener("pointerover", over); el.removeEventListener("pointerleave", hide); el.removeEventListener("pointerdown", hide); el.removeEventListener("focusin", focus); el.removeEventListener("focusout", hide); el.removeEventListener("scroll", hide, true); el.removeEventListener("keydown", key); };
  }, [root]);
  const s = on && byId(on.id);
  if (!s || !on) return null;
  const wrong = wrongWith(s), right = on.at.right + 192 < root.current!.getBoundingClientRect().right, coach = coachOf(s);
  return (
    <div className="cal-hint" aria-hidden="true" style={{ top: Math.min(Math.max(8, on.at.top), window.innerHeight - 190), ...(right ? { left: on.at.right + 8 } : { right: Math.max(8, window.innerWidth - on.at.left + 8) }) }}>
      <b>{s.name}</b>
      <span>{clockOf(s.starts_local)} to {clock(endOf(s) % 1440)}</span>
      <span>{s.space ?? "No room"}</span>
      {coach && <span>{coach}</span>}
      {wrong && <em>{wrong}</em>}
      {s.state === "planned" && <span>Not published</span>}
      {s.state !== "cancelled" && <span>{s.taken} of {s.capacity} booked</span>}
      {s.state !== "cancelled" && s.waiting > 0 && <span>{s.waiting} waiting</span>}
      <span>{kinds.get(s.group_id)?.name}</span>
    </div>
  );
}
