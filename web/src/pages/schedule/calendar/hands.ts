import { type KeyboardEvent, type PointerEvent, type RefObject, useCallback, useEffect, useRef, useState } from "react";
import { type Clash, type Place, placeOf, samePlace, type Session } from "../plan";

/** A place, and the column or row it lies in. */
export type At = { place: Place; key: string };
export type Take = { kind: "move" | "edge" | "draw"; s?: Session; from: At; /** How far into the class it was taken, in pixels. */ grab: { x: number; y: number }; /** Where a new one was begun. */ x: number; y: number };
export type Area = { left: number; top: number; width: number; height: number };
/** What a view knows of its own space. Points and areas count from the corner of everything it shows, not of the window. */
export type Surface = { at: (x: number, y: number, take: Take) => At | null; area: (at: At) => Area | null; step: (at: At, key: string, longer: boolean) => At | null; /** Where a new class may be begun. */ begin?: (x: number, y: number) => At | null; edge?: "bottom" | "right" };
export type Handling = {
  may: (s: Session) => boolean; byId: (id: string) => Session | undefined;
  check: (s: Session | undefined, to: Place) => Clash | null; words: (s: Session | undefined, to: Place) => string;
  drop: (s: Session, to: Place, clash: Clash | null) => void; draw?: (place: Place) => void; choose: (ids: string[]) => void;
};

const SLACK = 5, EDGE = 7, NEAR = 48;

/**
 * Picks up, lengthens and draws classes with a pointer or the keys.
 * What follows the hand is changed in the page directly, so the calendar below is not drawn again until something is put down.
 */
export function useHands(box: RefObject<HTMLElement | null>, surface: Surface, handling: Handling) {
  const ghost = useRef<HTMLDivElement>(null), latest = useRef({ surface, handling });
  latest.current = { surface, handling };
  const [spoken, setSpoken] = useState("");
  const held = useRef<{ take: Take; to: At; clash: Clash | null; by: "pointer" | "keys"; mark?: HTMLElement } | null>(null);
  const pressed = useRef<{ take?: Take; choosing?: boolean; id: number; x: number; y: number; cx: number; cy: number } | null>(null);
  const frame = useRef(0), dragged = useRef(false);

  const inside = useCallback((cx: number, cy: number) => { const el = box.current!, r = el.getBoundingClientRect(); return { x: cx - r.left + el.scrollLeft, y: cy - r.top + el.scrollTop }; }, [box]);
  const paint = useCallback((area: Area | null, words: string, wrong: string | null, look = "") => {
    const g = ghost.current;
    if (!g) return;
    g.hidden = !area;
    if (!area) return;
    g.className = `cal-ghost${wrong ? " wrong" : ""}${look}`;
    g.style.transform = `translate(${area.left}px, ${area.top}px)`;
    g.style.width = `${area.width}px`;
    // What is in the way is always read whole.
    g.style.height = wrong ? "auto" : `${area.height}px`;
    g.style.minHeight = `${area.height}px`;
    g.firstElementChild!.textContent = words;
    g.lastElementChild!.textContent = wrong ?? "";
  }, []);
  const put = useCallback((at: At) => {
    const h = held.current!, { surface, handling } = latest.current;
    if (samePlace(h.to.place, at.place) && h.to.key === at.key && !ghost.current?.hidden) return;
    h.to = at;
    h.clash = h.take.s && samePlace(at.place, h.take.from.place) ? null : handling.check(h.take.s, at.place);
    paint(surface.area(at), handling.words(h.take.s, at.place), h.clash?.says ?? null);
  }, [paint]);
  const start = useCallback((take: Take, by: "pointer" | "keys") => {
    const mark = take.s ? box.current!.querySelector<HTMLElement>(`[data-id="${take.s.id}"]`) ?? undefined : undefined;
    mark?.setAttribute("data-held", "");
    held.current = { take, to: take.from, clash: null, by, mark };
    ghost.current!.hidden = true;
    if (by === "pointer") box.current!.classList.add("dragging");
  }, [box]);
  const end = useCallback((keep: boolean) => {
    const h = held.current;
    cancelAnimationFrame(frame.current);
    pressed.current = null;
    held.current = null;
    paint(null, "", null);
    box.current?.classList.remove("dragging");
    if (!h) return;
    h.mark?.removeAttribute("data-held");
    const { handling } = latest.current, s = h.take.s;
    if (!keep) { if (s) setSpoken(`${s.name} was not moved.`); return; }
    if (!s) handling.draw?.(h.to.place);
    else if (samePlace(h.to.place, h.take.from.place)) setSpoken(`${s.name} was not moved.`);
    else { setSpoken(""); handling.drop(s, h.to.place, h.clash); }
  }, [box, paint]);

  useEffect(() => {
    // One look at the hand for each frame, however often the pointer reports.
    const follow = () => {
      const p = pressed.current, el = box.current;
      if (!p || !el) return;
      if (p.choosing) { const a = inside(p.x, p.y), b = inside(p.cx, p.cy); paint({ left: Math.min(a.x, b.x), top: Math.min(a.y, b.y), width: Math.abs(a.x - b.x), height: Math.abs(a.y - b.y) }, "", null, " choosing"); }
      else if (held.current) {
        const r = el.getBoundingClientRect(), pull = (at: number, from: number, to: number) => (at < from + NEAR ? at - from - NEAR : at > to - NEAR ? at - to + NEAR : 0) / 4;
        el.scrollBy(pull(p.cx, r.left, r.right), pull(p.cy, r.top, r.bottom));
        const { x, y } = inside(p.cx, p.cy), at = latest.current.surface.at(x, y, held.current.take);
        if (at) put(at);
      }
      frame.current = requestAnimationFrame(follow);
    };
    const move = (e: globalThis.PointerEvent) => {
      const p = pressed.current;
      if (!p || e.pointerId !== p.id) return;
      p.cx = e.clientX; p.cy = e.clientY;
      if (held.current || dragged.current || Math.hypot(p.cx - p.x, p.cy - p.y) < SLACK) return;
      dragged.current = true;
      document.getSelection()?.removeAllRanges();
      if (p.take) start(p.take, "pointer");
      frame.current = requestAnimationFrame(follow);
    };
    const up = (e: globalThis.PointerEvent) => {
      const p = pressed.current;
      if (!p || p.id !== e.pointerId) return;
      if (p.choosing && dragged.current && e.type === "pointerup") {
        const l = Math.min(p.x, p.cx), r = Math.max(p.x, p.cx), t = Math.min(p.y, p.cy), b = Math.max(p.y, p.cy);
        latest.current.handling.choose([...box.current!.querySelectorAll<HTMLElement>("[data-id]")].filter((el) => { const a = el.getBoundingClientRect(); return a.left < r && a.right > l && a.top < b && a.bottom > t; }).map((el) => el.dataset.id!));
      }
      end(e.type === "pointerup" && held.current !== null);
    };
    const escape = (e: globalThis.KeyboardEvent) => { if (e.key === "Escape" && (held.current || pressed.current)) { e.preventDefault(); e.stopPropagation(); end(false); } };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
    window.addEventListener("keydown", escape, true);
    return () => { cancelAnimationFrame(frame.current); window.removeEventListener("pointermove", move); window.removeEventListener("pointerup", up); window.removeEventListener("pointercancel", up); window.removeEventListener("keydown", escape, true); };
  }, [box, end, inside, paint, put, start]);

  const down = (e: PointerEvent) => {
    dragged.current = false;
    // A finger scrolls. On a phone a class is changed from its panel.
    if (e.button !== 0 || e.pointerType === "touch" || held.current) return;
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-id]"), base = { id: e.pointerId, x: e.clientX, y: e.clientY, cx: e.clientX, cy: e.clientY };
    if (el) {
      const s = handling.byId(el.dataset.id!);
      if (!s || e.metaKey || e.ctrlKey || e.shiftKey || !handling.may(s)) return;
      const r = el.getBoundingClientRect(), edge = surface.edge === "bottom" ? r.bottom - e.clientY < EDGE : surface.edge === "right" ? r.right - e.clientX < EDGE : false;
      pressed.current = { ...base, take: { kind: edge ? "edge" : "move", s, from: { place: placeOf(s), key: el.dataset.of ?? "" }, grab: { x: e.clientX - r.left, y: e.clientY - r.top }, x: 0, y: 0 } };
      return;
    }
    if ((e.target as HTMLElement).closest("button, [role=columnheader], [role=rowheader], .cal-heads, .cal-hours")) return;
    if (e.shiftKey) { e.preventDefault(); pressed.current = { ...base, choosing: true }; return; }
    const { x, y } = inside(e.clientX, e.clientY), from = handling.draw && surface.begin?.(x, y);
    if (from) pressed.current = { ...base, take: { kind: "draw", from, grab: { x: 0, y: 0 }, x, y } };
  };

  /** M picks a class up. True when the key was for something in the hand. */
  const key = (e: KeyboardEvent): boolean => {
    const h = held.current, el = (e.target as HTMLElement).closest<HTMLElement>("[data-id]");
    const taken = () => { e.preventDefault(); e.stopPropagation(); return true; };
    if (!h) {
      const s = el && e.key.toLowerCase() === "m" && !e.metaKey && !e.ctrlKey && !e.altKey ? handling.byId(el.dataset.id!) : undefined;
      if (!s || !handling.may(s)) return false;
      start({ kind: "move", s, from: { place: placeOf(s), key: el!.dataset.of ?? "" }, grab: { x: 0, y: 0 }, x: 0, y: 0 }, "keys");
      put(held.current!.to);
      setSpoken(`${s.name} picked up. Use the arrow keys to move it, Enter to drop it, or Escape to cancel.${surface.edge ? " Hold Shift with an arrow key to change the length." : ""}`);
      return taken();
    }
    if (h.by !== "keys") return false;
    if (e.key === "Tab") { end(false); return false; }
    if (e.key === "Enter" || e.key === " ") { end(true); return taken(); }
    if (!e.key.startsWith("Arrow")) return false;
    const next = surface.step(h.to, e.key, e.shiftKey);
    if (next) {
      put(next);
      const a = surface.area(next), view = box.current!;
      if (a) view.scrollTo({ left: Math.min(Math.max(view.scrollLeft, a.left + a.width - view.clientWidth + 8), Math.max(0, a.left - 200)), top: Math.min(Math.max(view.scrollTop, a.top + a.height - view.clientHeight + 8), Math.max(0, a.top - 60)) });
      setSpoken(`${handling.words(h.take.s, next.place)}. ${held.current!.clash ? `${held.current!.clash.says}. ${held.current!.clash.next}` : "Free."}`);
    }
    return taken();
  };
  return { ghost, spoken, down, key, /** Whether the click that follows ended a drag. */ wasDrag: () => { const was = dragged.current; dragged.current = false; return was; } };
}
