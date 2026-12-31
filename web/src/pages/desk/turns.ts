import { useCallback, useEffect, useRef, useState } from "react";

/** Each answer stands at least this long, so that everybody in a burst sees their own. */
const LEAST = 800;
/** After this the screen says that it is still asking. */
const SLOW = 1_500;

export type Turn<A> = { id: number; /** Empty while it is asked. */ answer?: A; slow?: boolean };

/**
 * One scan after another. All are asked at once and shown in the order they came, each with its own answer, whichever is answered first.
 * `stays` is how long an answer is shown when nobody comes after it.
 */
export function useTurns<A>({ ask, stays, onShow }: { ask: (text: string) => Promise<A>; stays: (answer: A) => number; onShow: (answer: A) => void }) {
  const its = useRef({ ask, stays, onShow });
  its.current = { ask, stays, onShow };
  const [now, setNow] = useState<Turn<A>>();
  const line = useRef<{ id: number; text: string; at: number; answer?: A }[]>([]), shown = useRef<{ id: number; at: number; until: number }>(undefined);
  const last = useRef(0), timer = useRef<number>(undefined);
  const step = useCallback(() => {
    clearTimeout(timer.current);
    const at = performance.now(), next = line.current[0], stands = shown.current;
    const later = (ms: number) => { timer.current = window.setTimeout(step, Math.max(0, ms)); };
    if (stands && at < (next ? stands.at + LEAST : stands.until)) return later((next ? stands.at + LEAST : stands.until) - at);
    shown.current = undefined;
    if (!next) return setNow(undefined);
    if (next.answer === undefined) {
      const slow = at - next.at >= SLOW;
      setNow({ id: next.id, slow });
      if (!slow) later(next.at + SLOW - at);
      return;
    }
    line.current.shift();
    shown.current = { id: next.id, at, until: at + its.current.stays(next.answer) };
    setNow({ id: next.id, answer: next.answer });
    its.current.onShow(next.answer);
    later(line.current.length ? LEAST : shown.current.until - at);
  }, []);
  const hear = useCallback((text: string) => {
    // Some scanners send one card twice. Until it is answered that is one scan.
    if (line.current.at(-1)?.text === text) return;
    const one: (typeof line.current)[number] = { id: ++last.current, text, at: performance.now() };
    line.current.push(one);
    step();
    void its.current.ask(text).then((answer) => { one.answer = answer; step(); });
  }, [step]);
  /** Something became of the answer that stands there. When another one stands there by now, nothing happens. */
  const change = useCallback((id: number, answer: A) => {
    if (shown.current?.id !== id) return;
    const at = performance.now();
    shown.current = { id, at, until: at + its.current.stays(answer) };
    setNow({ id, answer });
    its.current.onShow(answer);
    step();
  }, [step]);
  useEffect(() => () => clearTimeout(timer.current), []);
  return { now, hear, change };
}
