import { useMutation } from "@tanstack/react-query";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type NavigateOptions, useNavigate, useSearchParams } from "react-router";
import { type Key, once, spent } from "./api";
import { toast } from "./ui/toast";

/**
 * Sends one change. Every page that changes something does it with this, or with a hook that is built on it.
 * Pressing again after a failure sends the same key, because the answer may have been lost and the change made.
 * Only a success, or a key that cannot be sent again, makes a new one.
 */
export function useKept<A = void, R = unknown>(send: (what: A, key: Key) => Promise<R>, done?: (made: R, what: A) => unknown, failed?: (e: Error) => unknown) {
  const [key] = useState(once);
  return useMutation({
    mutationFn: (what: A) => send(what, key),
    onSuccess: (made, what) => { Object.assign(key, once()); return done?.(made, what); },
    onError: (e) => { if (spent(e)) Object.assign(key, once()); failed?.(e); },
  });
}

/** Whether the form that asks this is still open. It belongs in the form, because the page around it stays when only the form is closed. */
export function useOpen() {
  const open = useRef(false);
  useLayoutEffect(() => { open.current = true; return () => { open.current = false; }; }, []);
  return useCallback(() => open.current, []);
}

/**
 * Goes to another page once something is saved. Whoever left in the meantime stays where they are, and is told `says` there.
 * It is left out where the save says it already. -1 goes back one page. Every page that sends a change goes to other pages with this, never with useNavigate.
 */
export function useGoAfter() {
  const go = useNavigate(), open = useOpen();
  return useCallback((to: string | -1, says?: string, how?: { replace?: boolean; state?: unknown }) => { if (open()) void (to === -1 ? go(to) : go(to, how)); else if (says) toast(says); }, [go, open]);
}

/** What the address says after its question mark, and how to change it. A panel that closes itself after a save does it this way too, so it brings nobody back who left. */
export function useSearch() {
  const [query, put] = useSearchParams(), open = useOpen(), now = useRef(put);
  now.current = put;
  const set = useCallback((next: Parameters<typeof put>[0], how?: NavigateOptions) => { if (open()) now.current(next, how); }, [open]);
  return [query, set] as const;
}

/** The same for many changes that go one after another. Each has a key of its own under its id, and keeps it until Harbor has answered that one. */
export function useKeptEach() {
  const keys = useRef(new Map<string, Key>());
  return useCallback(async <R,>(id: string, send: (key: Key) => Promise<R>): Promise<R> => {
    const key = keys.current.get(id) ?? once();
    keys.current.set(id, key);
    try {
      const made = await send(key);
      keys.current.delete(id);
      return made;
    } catch (e) {
      if (spent(e)) keys.current.delete(id);
      throw e;
    }
  }, []);
}

/** Kept once the page goes away. Whatever waits for an answer before it sends stops waiting then, or it is never sent. */
export function useGone() {
  const [gone] = useState(() => { let say = () => {}; const kept = new Promise<undefined>((is) => { say = () => is(undefined); }); return { kept, say }; });
  useEffect(() => { window.addEventListener("pagehide", gone.say); return () => window.removeEventListener("pagehide", gone.say); }, [gone]);
  return gone.kept;
}

/** For changes that come faster than they are answered, such as scans. Each has a key of its own and waits for the one before, so none is lost and all are done in their order. When the page goes away, those that still wait are sent at once: `send` has to use `keepalive`. */
export function useKeptInTurn<A, R>(send: (what: A, key: Key) => Promise<R>, done: (made: R, what: A) => unknown, failed: (e: Error, what: A) => unknown) {
  const line = useRef<Promise<unknown>>(Promise.resolve()), now = useRef({ send, done, failed });
  now.current = { send, done, failed };
  const waiting = useRef(new Map<Key, A>()), early = useRef(new Map<Key, Promise<R>>());
  useEffect(() => {
    const leave = () => {
      for (const [key, what] of waiting.current) { const sent = now.current.send(what, key); sent.catch(() => undefined); early.current.set(key, sent); }
      waiting.current.clear();
    };
    window.addEventListener("pagehide", leave);
    return () => window.removeEventListener("pagehide", leave);
  }, []);
  return useCallback((what: A) => {
    const key = once();
    waiting.current.set(key, what);
    const turn = () => { const sent = early.current.get(key); waiting.current.delete(key); early.current.delete(key); return sent ?? now.current.send(what, key); };
    line.current = line.current.then(turn).then((made) => now.current.done(made, what), (e: Error) => now.current.failed(e, what));
  }, []);
}
