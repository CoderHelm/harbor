import { HarborError } from "@harborforclubs/client";

/** What one question to Harbor has come to. */
export type Answer<T> = { data?: T; error?: HarborError; loading: boolean };

type Entry = Answer<unknown> & { at: number; ask?: () => Promise<unknown>; run: number };

const FRESH = 30_000;
/** Before anything was asked. */
export const NOTHING: Answer<never> = { loading: true };

/** Answers kept for one provider, so two elements that need the same thing ask once. */
export class Store {
  readonly #all = new Map<string, Entry>();
  readonly #told = new Set<() => void>();

  constructor(initial: Record<string, unknown> = {}) {
    for (const [key, data] of Object.entries(initial)) this.#all.set(key, { data, loading: false, at: 0, run: 0 });
  }

  watch = (tell: () => void) => {
    this.#told.add(tell);
    return () => void this.#told.delete(tell);
  };

  get(key: string | null): Answer<unknown> {
    return (key !== null && this.#all.get(key)) || NOTHING;
  }

  /** Asks unless there is a fresh answer, or one on its way. */
  load(key: string, ask: () => Promise<unknown>, now = false): Promise<void> {
    const old = this.#all.get(key);
    if (old) old.ask = ask;
    if (old && !now && (old.loading || (Date.now() - old.at < FRESH && !old.error))) return Promise.resolve();
    const run = (old?.run ?? 0) + 1;
    // The old answer stays on the page while the new one comes.
    this.#set(key, { data: old?.data, loading: true, at: old?.at ?? 0, ask, run });
    const done = (part: Partial<Entry>) => {
      // Only the newest question counts, so a slow old answer never replaces a new one.
      if (this.#all.get(key)?.run === run) this.#set(key, { data: old?.data, loading: false, at: Date.now(), ask, run, ...part });
    };
    return ask().then(
      (data) => done({ data }),
      (e) => done({ error: e instanceof HarborError ? e : new HarborError({ detail: undefined, type: "unknown" }) }),
    );
  }

  /** Asks again for everything whose name begins with one of these. */
  async again(...starts: string[]): Promise<void> {
    const hit = [...this.#all].filter(([key, e]) => e.ask && starts.some((s) => key.startsWith(s)));
    await Promise.all(hit.map(([key, e]) => this.load(key, e.ask as () => Promise<unknown>, true)));
  }

  /** Forgets everything about the member, when somebody signs in or out. */
  forgetMember(): void {
    for (const key of this.#all.keys()) if (key.startsWith("me")) this.#all.delete(key);
    this.#tell();
  }

  #set(key: string, entry: Entry): void {
    this.#all.set(key, entry);
    this.#tell();
  }

  #tell(): void {
    for (const tell of this.#told) tell();
  }
}
