import { useRef } from "react";
import api, { ask } from "../../api";
import { phone } from "../../beside";
import { DEMO } from "../demo";

/** Whom the next press brings. Most can check in, some have something to settle, and now and then it is something from the shelf. */
const turns = ["active", "frozen", "active", "shelf", "owes"] as const;

async function code(club: string, n: number) {
  const turn = turns[n % turns.length]!;
  if (turn === "shelf") {
    const items = await ask(api.GET("/v1/stock", { params: { query: { club_id: club } } }));
    return items.flatMap((i) => i.barcodes)[n % 5];
  }
  const { people } = await ask(api.GET("/v1/people", { params: { query: { club_id: club, standing: turn, limit: 50 } } }));
  const who = people[(n * 7) % Math.max(1, people.length)];
  return who && (await ask(api.GET("/v1/people/{id}/entry-code", { params: { path: { id: who.id } } }))).code;
}

/**
 * Nobody in the demo has a card in hand. This reads the code of an invented member, as their phone would show it, and gives it to
 * the desk like a scanner. When the phone beside the desk shows its code, it is that one.
 */
export function useSample(club: string, onScan: (value: string) => void, onError: (e: unknown) => void) {
  const n = useRef(0);
  if (!DEMO) return undefined;
  return () => { if (phone.code) onScan(phone.code); else void code(club, n.current++).then((value) => { if (value) onScan(value); }, onError); };
}
