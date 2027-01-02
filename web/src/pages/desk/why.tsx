import type { Schemas } from "../../api";
import { money, soon } from "../../format";
import { inWords } from "../schedule/data";

/** Why somebody does not come in at once, in two or three words. A guest at the desk can read them. */
const short: Record<string, string> = {
  ok: "Can check in", booked: "Booked for a class",
  photo: "Photo needed", owes: "Payment overdue", unsigned: "Not signed", frozen: "Membership frozen", ended: "Membership ended", no_membership: "No membership", other_club: "Not at this club",
  not_started: "Not started yet", outside_hours: "Outside plan hours", blocked: "Restricted", closed: "Record closed", card_ended: "Card turned off", code_old: "Code expired", not_on_list: "Not on the door’s list", turned_away: "Declined at the desk", unknown: "Not recognized", not_read: "Card not read",
  code_used: "Code already used", pass_ended: "Signed out on this phone", clock_wrong: "Phone clock is wrong",
  ask_desk: "Needs a check", refused_there: "Refused in the current system", copy_old: "Data out of date", not_here_yet: "Not in Harbor yet", two_people: "Card of two people", without_answer: "No answer", not_asked: "Not asked yet",
};
export const shortWhy = (reason: string) => short[reason] ?? "Not checked in";
/** What the desk can put right, or somebody may decide. */
export const isSettled = (reason: string) => ["photo", "unsigned", "owes", "outside_hours", "frozen", "ask_desk", "copy_old", "not_here_yet", "two_people", "clock_wrong"].includes(reason);
/** The card or the code could not be read. */
export const isOfCode = (reason?: string) => ["not_read", "code_old", "code_used", "pass_ended"].includes(reason ?? "");
/** Another system decides, and Harbor asks it only when they check in. */
export const isAskedLater = (reason: string) => reason === "not_asked";
/** Checked in by the data in Harbor, because the system that decides did not answer. */
export const isUnanswered = (reason?: string) => reason === "without_answer";
/** A card a screen sent to the desk and Harbor knows no member for. It may be good in the system that decides, so then it is not called unknown. */
export const ofStranger = (reason: string) => (["ask_desk", "not_here_yet", "two_people"].includes(reason) ? shortWhy(reason) : "Card not recognized");
/** Only a manager can say more, so the desk shows no reason. */
export const isForManager = (reason: string) => reason === "blocked" || reason === "closed";
/** There is no plan at all, or none any more. */
export const isOver = (reason: string) => ["no_membership", "ended"].includes(reason);

/** The same in a column, where nothing ends with a full stop. */
export const inColumn = (words: string) => inWords(words).replace(/\.$/, "");

/** The one sentence under the answer. */
export function longWhy(card: Schemas["DeskCard"], currency: string, /** Says how much. */ amount = true) {
  const { reason, words } = card.decision;
  if (reason === "unsigned") return card.todos.filter((t) => t.code === "sign").map((t) => t.text).join(" ") || inWords(words);
  const debt = reason === "owes" && card.payers.find((p) => p.overdue_minor > 0);
  if (debt) return `Payment overdue${amount ? `, ${money(debt.overdue_minor, currency)}` : ""}${debt.overdue_since ? ` since ${soon(debt.overdue_since)}` : ""}.`;
  return inWords(words);
}
