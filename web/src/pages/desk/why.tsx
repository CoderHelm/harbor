import type { Schemas } from "../../api";
import { inWords } from "../schedule/data";

/** Why somebody is not let in, in two or three words. */
const short: Record<string, string> = {
  ok: "May come in",
  owes: "Overdue", unsigned: "Not signed", frozen: "Membership frozen", ended: "Membership ended", no_membership: "No membership", other_club: "Not at this club",
  not_started: "Not started yet", outside_hours: "Outside plan hours", blocked: "Blocked", closed: "Record closed", card_ended: "Card switched off", unknown: "Not known", not_read: "Not read",
  ask_desk: "To be checked", refused_there: "Refused by the other system", copy_old: "Data out of date", not_here_yet: "Not in Harbor yet", two_people: "Two people for one card", without_answer: "Without an answer", not_asked: "Not asked yet",
};
export const shortWhy = (reason: string) => short[reason] ?? "Check first";
/** What the desk can put right, or somebody may decide. Everything else is no. */
export const isQuestion = (reason: string) => ["unsigned", "owes", "outside_hours", "ask_desk", "copy_old", "not_here_yet", "two_people"].includes(reason);
/** Another system decides, and Harbor asks it only when they check in. */
export const isAskedLater = (reason: string) => reason === "not_asked";
/** Let in by the data in Harbor, because the system that decides did not answer. */
export const isUnanswered = (reason?: string) => reason === "without_answer";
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
