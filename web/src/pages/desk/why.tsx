import type { Schemas } from "../../api";
import { inWords } from "../schedule/data";

/** Why somebody is not let in, in two or three words. */
const short: Record<string, string> = {
  ok: "May come in", booked: "Booked in a class",
  owes: "Overdue", unsigned: "Not signed", frozen: "Membership frozen", ended: "Membership ended", no_membership: "No membership", other_club: "Not at this club",
  not_started: "Not started yet", outside_hours: "Outside plan hours", blocked: "Blocked", closed: "Record closed", card_ended: "Card switched off", unknown: "Not known", not_read: "Not read",
};
export const shortWhy = (reason: string) => short[reason] ?? "Not let in";
/** What the desk can put right, or somebody may decide. */
export const isSettled = (reason: string) => ["unsigned", "owes", "outside_hours", "frozen"].includes(reason);
/** These say something about the code and nothing about the person who holds it. */
export const isOfCode = (reason?: string) => reason === "not_read" || reason === "code_old";
/** There is no plan at all, or none any more. */
export const isOver = (reason: string) => ["no_membership", "ended"].includes(reason);

/** The same in a column, where nothing ends with a full stop. */
export const inColumn = (words: string) => inWords(words).replace(/\.$/, "");

/** The one sentence under the answer. */
export function longWhy(card: Schemas["DeskCard"]) {
  const { reason, words } = card.decision;
  if (reason === "unsigned") return card.todos.filter((t) => t.code === "sign").map((t) => t.text).join(" ") || inWords(words);
  return inWords(words);
}
