import { useEffect, useRef } from "react";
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
  return codeOf(club, turn, n);
}

async function codeOf(club: string, standing: "active" | "frozen" | "owes", n: number) {
  const { people } = await ask(api.GET("/v1/people", { params: { query: { club_id: club, standing, limit: 50 } } }));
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

/** What a visitor of the demo can hold in front of scan mode. */
export const samples = {
  yes: { name: "A member who may come in", note: "The answer is a yes" },
  no: { name: "A member who may not", note: "Their membership is frozen, or a bill is open" },
  again: { name: "Half a code", note: "The phone moved while it was read" },
  four: { name: "Four people in a row", note: "Yes, yes, no, yes" },
} as const;
export type Sample = keyof typeof samples;

let count = 0;
export async function demoCodes(club: string, what: Sample) {
  const wanted = { yes: ["yes"], no: ["no"], again: ["again"], four: ["yes", "yes", "no", "yes"] }[what];
  const codes = await Promise.all(wanted.map(async (w) => { const n = ++count, code = await codeOf(club, w === "no" ? (n % 2 ? "frozen" : "owes") : "active", n); return w === "again" ? code?.slice(0, 100) : code; }));
  return codes.filter((c) => c !== undefined);
}

const SAMPLE = "harbor-demo-sample";
export const holdUp = (what: Sample) => window.dispatchEvent(new CustomEvent(SAMPLE, { detail: what }));
/** Hears what a visitor chose in the bar of the demo. */
export function useSamples(onSample: (what: Sample) => void) {
  const now = useRef(onSample);
  now.current = onSample;
  useEffect(() => {
    if (!DEMO) return;
    const hear = (e: Event) => now.current((e as CustomEvent<Sample>).detail);
    window.addEventListener(SAMPLE, hear);
    return () => window.removeEventListener(SAMPLE, hear);
  }, []);
}
