import api, { ask, Failure, type Key, type Schemas } from "../../api";

type Sale = Schemas["Sale"];
/** What was sent. `change` is what goes back to whoever paid in cash. `no` says why it was not done, and `sale` what was made. */
type Kept = { key: Key; total: number; change: number; by: string; at: number; club: string; no?: string; sale?: Sale };
export type SentSale = Kept & { body: Schemas["NewSale"] };
/** Things that came back. `of` is the sale they were bought in. */
export type SentReturn = Kept & { of: string; receipt: number; back: Schemas["NewReturn"] };
export type Sent = SentSale | SentReturn;

const NAME = "harbor-desk-sent";
/** Harbor knows a key for a day. After that the same would be done a second time. */
const LONGEST = 20 * 3_600_000;
/** An answer that takes longer is not waited for. It is asked for again. */
const PATIENCE = 20_000;
/** What lies in the drawer or the bank already when it is written down. Any other way takes the money only when the sale is made. */
const HANDED_OVER = ["cash", "check", "wire"];

let kept: Sent[] = JSON.parse(sessionStorage.getItem(NAME) ?? "[]");
/** Sent by this page for the first time, and not answered yet. */
const sending = new Set<string>();
const listeners = new Set<() => void>();
export const idOf = (s: Sent) => s.key["idempotency-key"];

function keep(next: Sent[]) {
  kept = next;
  // The code of a gift card is as good as money. A sale paid with one is only asked about, so it is not needed again.
  sessionStorage.setItem(NAME, JSON.stringify(kept.filter((s) => !s.sale), (name, value: unknown) => (name === "code" ? undefined : value)));
  for (const heard of listeners) heard();
}

export const listen = (heard: () => void) => { listeners.add(heard); return () => { listeners.delete(heard); }; };
export const allSent = () => kept;
export const forget = (sent: Sent) => keep(kept.filter((s) => idOf(s) !== idOf(sent)));
/** Whoever sells the next thing has seen how the last ones ended. */
export const seen = () => { if (kept.some((s) => s.sale)) keep(kept.filter((s) => !s.sale)); };
/** What this page is not waiting for already. */
export const lost = (all = kept) => all.filter((s) => !sending.has(idOf(s)));
export const tooOld = (s: Sent) => Date.now() - s.at > LONGEST;
export const open = (s: Sent) => !s.no && !s.sale && !tooOld(s);
/** Whether sending it once more takes nothing that was not handed over. */
export const handedOver = (s: Sent) => "of" in s || s.body.payments.every((p) => HANDED_OVER.includes(p.method));

/**
 * Whether Harbor said that this is not done. A connection that was cut, a server in trouble, too much at once or an
 * answer that is not Harbor's says nothing about it. Neither does a door that is shut to a second try: the first may have
 * come through.
 */
export function refused(e: unknown, first: boolean) {
  if (!(e instanceof Failure) || !e.kind || e.kind === "in_use" || e.status < 400 || e.status >= 500) return false;
  return ![401, 408, 425, 429].includes(e.status) && (first || e.status !== 403);
}

/** The sale or return, or nothing while it is not known. Throws when Harbor refused it. */
async function send(sent: Sent, first: boolean): Promise<Sale | undefined> {
  const { key } = sent, how = { keepalive: true, signal: AbortSignal.timeout(PATIENCE) };
  try {
    const made = await ("of" in sent
      ? ask(api.POST("/v1/desk/sales/{id}/returns", { ...how, headers: key, params: { path: { id: sent.of } }, body: sent.back }))
      : ask(api.POST("/v1/desk/sales", { ...how, headers: key, body: sent.body })));
    return made?.id ? made : undefined;
  } catch (e) {
    if (refused(e, first)) throw e;
    return undefined;
  }
}

/** Sends it. It arrives also when the page goes away, and is kept until Harbor has said whether it was done. Without an answer there is nothing to give back. */
async function begin(sent: Sent) {
  const id = idOf(sent);
  sending.add(id);
  keep([...kept, sent]);
  try {
    const made = await send(sent, true);
    sending.delete(id);
    if (made) forget(sent); else keep([...kept]);
    return made;
  } catch (e) {
    sending.delete(id);
    forget(sent);
    throw e;
  }
}
type New<T extends Sent> = Omit<T, "at">;
export const sendSale = (sale: New<SentSale>) => begin({ ...sale, key: { ...sale.key }, at: Date.now() });
export const sendReturn = (back: New<SentReturn>) => begin({ ...back, key: { ...back.key }, at: Date.now() });

/** How it ended, or nothing while that is not known. */
async function endOf(sent: Sent): Promise<Pick<Kept, "no" | "sale"> | undefined> {
  const { key } = sent;
  if (!handedOver(sent)) {
    try {
      const { sale } = await ask(api.POST("/v1/desk/sales/ended", { headers: key, body: { club_id: sent.club, sent_by: sent.by }, signal: AbortSignal.timeout(PATIENCE) }));
      return sale?.id ? { sale } : sale === null ? { no: "It never reached Harbor, so nothing was charged." } : undefined;
    } catch {
      return undefined;
    }
  }
  try {
    // A key belongs to whoever sent it. From anybody else the same would be done once more.
    if ((await ask(api.GET("/v1/session"))).id !== sent.by) return undefined;
    const sale = await send(sent, false);
    return sale && { sale };
  } catch (e) {
    return refused(e, false) ? { no: (e as Error).message } : undefined;
  }
}

/** Asks with its own key how it ended. What was handed over and never arrived is written down now. Anything else is only asked about. */
export async function askAgain(sent: Sent) {
  const end = await endOf(sent);
  if (end) keep(kept.map((s) => (idOf(s) === idOf(sent) ? { ...s, ...end } : s)));
}
