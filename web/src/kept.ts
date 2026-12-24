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

/** For changes that come faster than they are answered, such as scans. Each has a key of its own and waits for the one before, so none is lost and all are done in their order. */
export function useKeptInTurn<A, R>(send: (what: A, key: Key) => Promise<R>, done: (made: R, what: A) => unknown, failed: (e: Error, what: A) => unknown) {
  const line = useRef<Promise<unknown>>(Promise.resolve()), now = useRef({ send, done, failed });
  now.current = { send, done, failed };
  return useCallback((what: A) => {
    const key = once();
    line.current = line.current.then(() => now.current.send(what, key)).then((made) => now.current.done(made, what), (e: Error) => now.current.failed(e, what));
  }, []);
}
