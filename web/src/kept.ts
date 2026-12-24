import { useMutation } from "@tanstack/react-query";
import { useCallback, useRef, useState } from "react";
import { type Key, once, spent } from "./api";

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
