import { type KeyboardEvent, type PointerEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { type Clash, clash, clock, dayOf, localOf, type Place, placeOf, type RoomNames, type Session, samePlace, type Timetable } from "./plan";

/** Something picked up: with a pointer, by its lower edge to change how long it is, or with the keys. */
export type Held = { session: Session; from: Place; to: Place; clash: Clash | null; by: "pointer" | "edge" | "keys"; x: number; y: number };

type Options = {
  timetable: Timetable;
  rooms: RoomNames;
  may: (s: Session) => boolean;
  /** The place under a point. `grab` is how far below the top of the block it was taken. */
  under: (x: number, y: number, held: Held, grab: number) => Place | null;
  /** The place one column to a side. */
  beside: (to: Place, columns: number) => Place;
  drop: (s: Session, to: Place) => void;
  say: (day: string) => string;
};

const STEP = 5;
/** How far a pointer travels before a press becomes a drag. */
const SLACK = 5;

export function useMove(o: Options) {
  const [held, setHeld] = useState<Held | null>(null);
  const [spoken, setSpoken] = useState("");
  const latest = useRef(o);
  const now = useRef<Held | null>(null);
  const pressed = useRef<{ session: Session; x: number; y: number; grab: number; edge: boolean; id: number } | null>(null);
  const dragged = useRef(false);
  useEffect(() => { latest.current = o; });

  const set = useCallback((h: Held | null) => { now.current = h; setHeld(h); }, []);
  const to = useCallback((h: Held, place: Place, x = h.x, y = h.y) => {
    const { timetable, rooms } = latest.current;
    const next = { ...h, to: place, x, y, clash: samePlace(place, h.from) ? null : clash(timetable, { ...h.session, ...rooms.around(h.session, place.space_id) }, place, rooms) };
    set(next);
    return next;
  }, [set]);
  const tell = useCallback((h: Held) => {
    const { rooms, say } = latest.current;
    const where = h.to.space_id ? `, ${rooms.get(h.to.space_id) ?? ""}` : "";
    const start = h.to.start % 1440;
    setSpoken(`${say(dayOf(localOf(h.to.start)))}, ${clock(start)} to ${clock(start + h.to.minutes)}${where}. ${h.clash ? `${h.clash.says}. ${h.clash.next}` : "Free."}`);
  }, []);
  const finish = useCallback((keep: boolean) => {
    const h = now.current;
    pressed.current = null;
    if (!h) return;
    set(null);
    if (!keep || samePlace(h.from, h.to)) setSpoken(`${h.session.name} was not moved.`);
    else if (h.clash) setSpoken(`${h.clash.says}. It was not moved.`);
    else { setSpoken(""); latest.current.drop(h.session, h.to); }
  }, [set]);

  // Followed on the window, so a fast hand never loses the block.
  useEffect(() => {
    const move = (e: globalThis.PointerEvent) => {
      const p = pressed.current;
      if (!p || e.pointerId !== p.id) return;
      let h = now.current;
      if (!h) {
        if (Math.hypot(e.clientX - p.x, e.clientY - p.y) < SLACK) return;
        const from = placeOf(p.session);
        h = { session: p.session, from, to: from, clash: null, by: p.edge ? "edge" : "pointer", x: e.clientX, y: e.clientY };
        dragged.current = true;
        document.getSelection()?.removeAllRanges();
      }
      to(h, latest.current.under(e.clientX, e.clientY, h, p.grab) ?? h.to, e.clientX, e.clientY);
    };
    const up = (e: globalThis.PointerEvent) => { if (pressed.current?.id === e.pointerId) finish(e.type === "pointerup"); };
    const escape = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape" || !now.current) return;
      e.preventDefault();
      e.stopPropagation();
      finish(false);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
    window.addEventListener("keydown", escape, true);
    return () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      window.removeEventListener("keydown", escape, true);
    };
  }, [finish, to]);

  // Near the top or the bottom of the window the page moves along.
  const dragging = held !== null && held.by !== "keys";
  useEffect(() => {
    if (!dragging) return;
    let frame = 0;
    const roll = () => {
      const h = now.current;
      const edge = 56;
      const pull = !h ? 0 : h.y > window.innerHeight - edge ? h.y - window.innerHeight + edge : h.y < edge ? h.y - edge : 0;
      if (h && pull) {
        const before = window.scrollY;
        window.scrollBy(0, pull / 4);
        const place = window.scrollY !== before && latest.current.under(h.x, h.y, h, pressed.current?.grab ?? 0);
        if (place) to(h, place);
      }
      frame = requestAnimationFrame(roll);
    };
    frame = requestAnimationFrame(roll);
    return () => cancelAnimationFrame(frame);
  }, [dragging, to]);

  const grip = useMemo(() => ({
    down(e: PointerEvent, session: Session, edge = false) {
      dragged.current = false;
      // A finger scrolls. On a phone a session is moved from its panel.
      if (e.button !== 0 || e.pointerType === "touch" || !latest.current.may(session)) return;
      e.stopPropagation();
      const box = (e.currentTarget as HTMLElement).closest("[data-session]")?.getBoundingClientRect();
      pressed.current = { session, x: e.clientX, y: e.clientY, grab: box ? e.clientY - box.top : 0, edge, id: e.pointerId };
    },
    /** Whether the click that follows ended a drag, so that it does not open the session too. */
    wasDrag: () => { const was = dragged.current; dragged.current = false; return was; },
    key(e: KeyboardEvent, session: Session) {
      const h = now.current;
      const taken = () => { e.preventDefault(); e.stopPropagation(); };
      if (!h) {
        if (e.key.toLowerCase() !== "m" || e.metaKey || e.ctrlKey || e.altKey || !latest.current.may(session)) return;
        taken();
        const from = placeOf(session);
        set({ session, from, to: from, clash: null, by: "keys", x: 0, y: 0 });
        setSpoken(`${session.name} picked up. Use the arrow keys to move it, Shift with up or down to change the length, Enter to drop it, or Escape to cancel.`);
        return;
      }
      if (h.by !== "keys" || h.session.id !== session.id) return;
      if (e.key === "Tab") return finish(false);
      if (e.key === "Enter" || e.key === " ") { taken(); return finish(true); }
      const at = h.to;
      const dir = e.key === "ArrowUp" ? -STEP : e.key === "ArrowDown" ? STEP : 0;
      const next = dir ? (e.shiftKey ? { ...at, minutes: Math.max(STEP, at.minutes + dir) } : { ...at, start: at.start + dir })
        : e.key === "ArrowLeft" ? latest.current.beside(at, -1) : e.key === "ArrowRight" ? latest.current.beside(at, 1) : null;
      if (!next) return;
      taken();
      // Only the arrows to the side change the day.
      if (dir && Math.floor(next.start / 1440) !== Math.floor(at.start / 1440)) return;
      tell(to(h, next));
    },
  }), [finish, set, tell, to]);

  return { held, spoken, grip };
}
