/** The release these pages were built for. The server writes it into the page. */
const own = document.documentElement.dataset.version;
const LOADED = "harbor-loaded";
let other = false, sending = 0;

/** Whoever wants to know that something was changed, and at which address. */
export const changed = new Set<(address: string) => void>();

/** Every request goes through here, so it is known whether a change is on its way and which release answers. */
export const fetch: typeof window.fetch = async (what, more) => {
  const method = more?.method ?? (what instanceof Request ? what.method : "GET"), changes = method !== "GET" && method !== "HEAD";
  if (changes) sending++;
  try {
    const answer = await window.fetch(what, more), says = answer.headers.get("x-harbor-version");
    if (own && says) other = says !== own;
    if (changes && answer.ok) for (const tell of changed) tell(what instanceof Request ? what.url : String(what));
    return answer;
  } finally {
    if (changes) sending--;
  }
};

/** Waits until nothing is being sent. */
export const quiet = async () => { while (sending) await new Promise((done) => setTimeout(done, 200)); };

const typed = new Set<Element>();
document.addEventListener("input", (e) => { if (e.target instanceof Element) typed.add(e.target); }, { capture: true, passive: true });
/** Whether something that somebody typed or chose is still on the page. */
const written = () => { for (const field of typed) if (!field.isConnected) typed.delete(field); return typed.size > 0; };

/** Loads the pages of the new release, where nothing can be lost by it. Not again for ten minutes, since two releases can answer side by side for a while. */
export function renew(busy: boolean) {
  if (!other || busy || sending || written() || document.querySelector("dialog[open]")) return;
  if (Date.now() - Number(sessionStorage.getItem(LOADED)) < 600_000) return;
  sessionStorage.setItem(LOADED, String(Date.now()));
  window.location.reload();
}
