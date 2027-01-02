import { HarborError } from "./errors.ts";

export type Fetch = (request: Request) => Promise<Response>;
export type Retry = {
  /** How many times to try in all. 3 when left out, and 1 never repeats. */
  tries?: number;
  /** The longest wait between two tries, in milliseconds. 10 seconds when left out. */
  longest?: number;
};

const BUSY = new Set([429, 502, 503, 504]);
const CHANGES = new Set(["POST", "PUT", "PATCH", "DELETE"]);

/**
 * A fetch that tries again when the network drops or Harbor is busy. A change carries one
 * Idempotency-Key through all its tries, so it is done once however often it arrives.
 */
export function steady(fetch: Fetch, retry: Retry = {}): Fetch {
  const { tries = 3, longest = 10_000 } = retry;
  return async (first) => {
    let request = first;
    if (CHANGES.has(request.method) && !request.headers.has("idempotency-key")) {
      const headers = new Headers(request.headers);
      headers.set("idempotency-key", crypto.randomUUID());
      request = new Request(request, { headers });
    }
    for (let n = 1; ; n++) {
      let wait = Math.min(longest, 250 * 2 ** n) * (0.5 + Math.random() / 2);
      try {
        const response = await fetch(request.clone());
        if (n >= tries || !BUSY.has(response.status)) return response;
        const asked = Number(response.headers.get("retry-after")) * 1000;
        // Told to wait longer than a person would: say so instead.
        if (asked > longest) return response;
        if (asked > 0) wait = asked;
      } catch (error) {
        if (request.signal.aborted || error instanceof HarborError) throw error;
        if (n >= tries) throw new HarborError({ type: "offline", detail: "Harbor could not be reached. Check your connection and try again." });
      }
      await pause(wait, request.signal);
    }
  };
}

function pause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((done, stop) => {
    const end = () => {
      clearTimeout(timer);
      stop(signal.reason);
    };
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", end);
      done();
    }, ms);
    signal.addEventListener("abort", end, { once: true });
  });
}
