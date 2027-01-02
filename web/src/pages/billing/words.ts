import type { Schemas } from "../../api";
import { money } from "../../format";

type Entry = Schemas["AuditEntry"];
const said: Record<string, string> = {
  "payment.taken": "Took a payment from", "payment.taken_despite_restore": "Was told that an earlier payment may be missing after a restore, and still took one from", "payment.taken_unchecked": "Harbor could not check whether the database was restored, and staff still took a payment from", "payment.taken_beside": "Took other money beside a payment that can still come from", "payment.paid": "Payment arrived from", "payment.declined": "Payment refused for", "payment.refunded": "Refunded", "payment.looked_at": "Looked into a payment of", "payment.kept_as_credit": "Kept money as credit for", "payment.news_not_read": "Could not act on what the provider said about a payment of",
  "payment_method.added": "Added a way to pay for", "payment_method.removed": "Removed a way to pay of", "payment_method.ended": "Ended a way to pay of", "payment_method.finished": "A way to pay cannot be used any more:", "payment_method.renewed": "The bank sent a new last day for a card of", "payment_method.new_details": "The bank sent new details for a way to pay of", "payment_method.reference_fixed": "Put right the reference of a way to pay of", "payment_method.chosen": "Chose which way to pay is used first for",
  "refund.asked": "Asked for a refund for", "refund.failed": "A refund did not go through for", "credit.given": "Gave credit to", "credit.used": "Paid with account credit for", "credit.explained": "Said what a credit was for",
  "credit_note.issued": "Made a credit note for", "invoice.issued": "Sent an invoice to", "invoice.credited": "Took an amount off a bill of", "invoice.kept": "Kept the bill of an ended place for", "invoice.installments_agreed": "Agreed to be paid in parts by",
  "gift_card.sold": "Sold a gift card to", "gift_card.used": "Used a gift card for", "deposit.recorded": "Recorded a deposit", "deposit.matched": "Said whose a deposit was", "payout_line.settled": "Settled a line of a payout", "payout_line.given": "Said which club a line of a shared payout belongs to", "payout_fees.chosen": "Chose the club that gets a kind of fee", "payout_fees.ended": "Ended the choice of a club for a kind of fee",
  "write_off.asked": "Asked to write off a debt of", "write_off.approved": "Wrote off a debt of", "write_off.refused": "Refused to write off a debt of", "debt.promised": "Wrote down a promise to pay by",
  "account.updated": "Changed how bills are paid by", "account.blocked": "Blocked for not paying:", "bill.split": "Shared the bill of", "bill.split_changed": "Changed who shares the bill of", "bill.split_ended": "Ended a shared bill of", "bill.split_removed": "Took back a shared bill of",
  "membership.month_billed": "Billed a month that was left out for", "membership.month_not_billed": "Decided not to bill a month for",
  "booking.fee_billed": "Billed a booking fee to", "booking.fee_waived": "Let a booking fee go for",
  "billing_run.previewed": "Worked out a billing run", "billing_run.compared": "Compared a billing run with another system", "billing_run.approved": "Approved a billing run", "billing_run.started": "Started a billing run",
  "billing.put_back": "Paused automatic charges after a restore", "billing.resumed": "Resumed automatic charges after a restore", "billing_run.paused": "Paused a billing run", "billing_run.resumed": "Went on with a billing run", "billing_run.dropped": "Dropped a billing run", "provider_account.refused": "The payment provider refused the club", "provider_account.works_again": "Said that the payment provider works again", "billing_amount.confirmed": "Confirmed a high amount for", "billing_price.confirmed": "Confirmed a high price at", "billing_price.refused": "Said that a high price is wrong at", "billing_by_itself.on": "Let Harbor bill a club by itself", "billing_by_itself.off": "Stopped Harbor from billing a club by itself", "billing_by_itself.changed": "Changed when Harbor bills a club",
  "billing_by_itself.paused": "Paused the billing that starts by itself", "billing_by_itself.resumed": "Let the billing that starts by itself go on", "billing_settings.updated": "Changed the billing setup", "company.billing_changed": "Changed the bills to a company",
};

/** What happened to money, in words, and how much it was. On the page of one person their name is left out. */
export function moneyWords(e: Entry, own?: boolean): string | undefined {
  const text = said[e.action];
  if (!text) return undefined;
  return own || !e.person_id ? text.replace(/( to| from| for| of| by|:)$/, "") : text;
}
export function moneyDetail(e: Entry): string[] {
  if (!said[e.action]) return [];
  const a = (e.after ?? {}) as { amount_minor?: unknown; currency?: unknown; reason?: unknown };
  return [typeof a.amount_minor === "number" && typeof a.currency === "string" && money(a.amount_minor, a.currency), typeof a.reason === "string" && a.reason].filter((x): x is string => Boolean(x));
}
