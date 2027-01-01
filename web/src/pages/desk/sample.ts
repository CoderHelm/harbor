import { useEffect, useRef } from "react";
import api, { ask } from "../../api";
import { phone } from "../../beside";
import { useCan } from "../billing/shared";
import { DEMO } from "../demo";

type Kind = "active" | "frozen" | "ended" | "owes" | "shelf";
/** Whether the desk lets them in, where the sample says so. */
const comesIn: Partial<Record<Kind, boolean>> = { active: true, frozen: false, ended: false };

/** Somebody of this kind, with the code their phone shows. What the desk would say is read first, so that a sample does what its name says. */
async function codeOf(club: string, kind: Kind, n: number) {
  if (kind === "shelf") {
    const items = await ask(api.GET("/v1/stock", { params: { query: { club_id: club } } }));
    return items.flatMap((i) => i.barcodes)[n % 5];
  }
  const { people } = await ask(api.GET("/v1/people", { params: { query: { club_id: club, standing: kind, limit: 50 } } }));
  for (let i = 0; i < Math.min(5, people.length); i++) {
    const path = { id: people[(n * 7 + i) % people.length]!.id }, wanted = comesIn[kind];
    if (wanted !== undefined && (await ask(api.GET("/v1/desk/people/{id}", { params: { path, query: { club_id: club } } }))).decision.allowed !== wanted) continue;
    return (await ask(api.GET("/v1/people/{id}/entry-code", { params: { path } }))).code;
  }
  return undefined;
}
/** The first of these kinds that the club has, so that no press is without an answer. */
async function firstOf(club: string, kinds: Kind[], n: number) {
  for (const kind of kinds) {
    const code = await codeOf(club, kind, n);
    if (code) return code;
  }
  throw new Error("The club has no sample.");
}

/**
 * Nobody in the demo has a card in hand. This reads the code of an invented member, as their phone would show it, and gives it to
 * the desk like a scanner. When the phone beside the desk shows its code, it is that one.
 */
export function useSample(club: string, onScan: (value: string) => void, onError: (e: unknown) => void) {
  const n = useRef(0), bills = useCan(club)("billing.read");
  if (!DEMO) return undefined;
  // Whom the next press brings. Most can check in, some have something to settle, and now and then it is something from the shelf.
  // Who owes is asked only by a role that may see bills.
  const turns: Kind[] = ["active", "frozen", "active", "shelf", bills ? "owes" : "ended"];
  return () => {
    if (phone.code) return onScan(phone.code);
    const at = n.current++, turn = at % turns.length;
    void firstOf(club, [...turns.slice(turn), ...turns.slice(0, turn)], at).then(onScan, onError);
  };
}

/** What a visitor of the demo can hold in front of scan mode. */
export const samples = {
  yes: { name: "A member who may come in", note: "The answer is a yes" },
  no: { name: "A member who may not", note: "Their membership is frozen or has ended" },
  again: { name: "Half a code", note: "The phone moved while it was read" },
  four: { name: "Four people in a row", note: "Yes, yes, no, yes" },
} as const;
export type Sample = keyof typeof samples;

let count = 0, refused = 0;
export function demoCodes(club: string, what: Sample) {
  const wanted = { yes: ["yes"], no: ["no"], again: ["again"], four: ["yes", "yes", "no", "yes"] }[what];
  return Promise.all(wanted.map(async (w) => {
    // Frozen and ended in turn. Every role that can open scan mode may ask for both.
    const kinds: Kind[] = w !== "no" ? ["active"] : refused++ % 2 ? ["ended", "frozen"] : ["frozen", "ended"];
    const code = await firstOf(club, kinds, ++count);
    return w === "again" ? code.slice(0, 100) : code;
  }));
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
