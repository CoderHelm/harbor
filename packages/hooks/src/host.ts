import { type Store, memory } from "@harborforclubs/client";

/** What a page and a phone app do differently. The components for each bring their own. */
export type Host = {
  /** Opens an address: a page of your own, the payment provider's page, or a page of Harbor. */
  open(address: string): void | Promise<void>;
  /** Where somebody who was sent to pay comes back to. Nothing for the address members come back to after signing in. */
  here(): string;
  /** The same, with something to go on with. Nothing where people come back to the screen they left. */
  carry(name: string, value: string): string | undefined;
  /** What was carried back, once. */
  carried(name: string): string | null;
  /** Whether the address may hold a sign-in to finish. */
  arrives: boolean;
  online(): boolean;
  /** Calls when the network comes or goes, and when somebody looks at the app again. Gives back a function that stops it. */
  watch(tell: () => void): () => void;
  /** Makes the screen bright while an entry code is on it, and gives back a function that ends that. A browser cannot. */
  bright?(): () => void;
  /** Where the entry code is kept for when there is no network. */
  keep(): Store;
};

const address = () => new URL(window.location.href);

/** The host of a page. */
export const page: Host = {
  open: (to) => window.location.assign(to),
  here: () => address().href.split("#")[0] ?? "",
  carry(name, value) {
    const at = address();
    at.searchParams.set(name, value);
    return at.href;
  },
  carried(name) {
    const at = address();
    const found = at.searchParams.get(name);
    if (found === null) return null;
    at.searchParams.delete(name);
    window.history.replaceState(window.history.state, "", at.href);
    return found;
  },
  arrives: true,
  online: () => navigator.onLine !== false,
  watch(tell) {
    const seen = () => document.visibilityState === "visible" && tell();
    window.addEventListener("online", tell);
    window.addEventListener("offline", tell);
    document.addEventListener("visibilitychange", seen);
    return () => {
      window.removeEventListener("online", tell);
      window.removeEventListener("offline", tell);
      document.removeEventListener("visibilitychange", seen);
    };
  },
  keep() {
    try {
      return window.localStorage;
    } catch {
      return memory();
    }
  },
};
