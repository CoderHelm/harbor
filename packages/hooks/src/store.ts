import { HarborError } from "@harborforclubs/client";

/** What came, and when it was true. */
export type Told<T> = { data: T; asOf?: string };

/** What one question to Harbor has come to. */
export type Answer<T> = {
  /** Stays while a newer one comes, and when asking again did not work. */
  data?: T;
  error?: HarborError;
  loading: boolean;
  /** When `data` was true. Earlier than now when another system decides and Harbor holds a copy. */
  asOf?: string;
};

type Ask = () => Promise<Told<unknown>>;
type Entry = Answer<unknown> & { at: number; ask?: Ask; run: number };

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
  load(key: string, ask: Ask, now = false): Promise<void> {
    const old = this.#all.get(key);
    if (old) old.ask = ask;
    if (old && !now && (old.loading || (Date.now() - old.at < FRESH && !old.error))) return Promise.resolve();
    const run = (old?.run ?? 0) + 1;
    // The old answer stays on the page while the new one comes.
    const kept = { data: old?.data, asOf: old?.asOf, ask, run };
    this.#set(key, { ...kept, error: old?.error, loading: true, at: old?.at ?? 0 });
    const done = (part: Partial<Entry>) => {
      // Only the newest question counts, so a slow old answer never replaces a new one.
      if (this.#all.get(key)?.run === run) this.#set(key, { ...kept, loading: false, at: Date.now(), ...part });
    };
    return ask().then(
      ({ data, asOf }) => done({ data, asOf }),
      (e) => done({ error: e instanceof HarborError ? e : new HarborError({}) }),
    );
  }

  /** Asks again for everything whose name begins with one of these. */
  async again(...starts: string[]): Promise<void> {
    const hit = [...this.#all].filter(([key, e]) => e.ask && starts.some((s) => key.startsWith(s)));
    await Promise.all(hit.map(([key, e]) => this.load(key, e.ask as Ask, true)));
  }

  /** Asks again for what did not come or has grown old, when the network or the person is back. */
  async wake(): Promise<void> {
    await Promise.all([...this.#all].map(([key, e]) => e.ask && this.load(key, e.ask)));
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
