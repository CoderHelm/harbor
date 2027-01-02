import { local } from "../format";

// The names of the import format as a person would say them. The spreadsheet of refused rows keeps the names.
export const columns: Record<string, string> = {
  id: "number", adult_said: "mark for an adult", all_bookings: "mark for every booking", as_of: "day of the balance", at_time: "time", bill_email: "email for bills", billed_through: "last day billed", billing_cadence: "how often it is billed",
  birth_date: "birth date", booked_at: "time of the booking", cancel_reason: "reason for leaving", class_type_id: "type of class", club_id: "club", coach_id: "coach",
  commitment_ends_on: "end of the commitment", commitment_months: "months of commitment", company_id: "company", contact_email: "email of the contact", contact_name: "name of the contact",
  ends_on: "last day", expires_on: "day it expires", first_name: "first name", from_person_id: "first person", home_club_id: "home club", household_id: "household",
  is_default: "one to charge", is_primary: "main one", joined_on: "day they joined", last_name: "last name", left_on: "day they left", line1: "first line of the address", line2: "second line of the address",
  membership_id: "membership", notice_days: "days of notice", payer_company_id: "company that pays", payer_person_id: "person who pays", payer_ref: "payer's reference", people_covered: "number of people covered",
  person_id: "person", plan_id: "plan", po_number: "order number", postal_code: "postal code", preferred_name: "preferred name", primary_person_id: "main person", room_id: "room",
  series_date: "date in the weekly time", series_id: "weekly time", session_id: "class", starts_at: "start", starts_on: "first day", tax_number: "tax number", terms_days: "days to pay",
  time_zone: "time zone", to_person_id: "second person", token_ref: "payment reference", written_at: "time it was written", open: "amount still open", refunded: "amount given back",
  agreed_on: "day it was agreed", due_on: "day it is due", ended_on: "day it ended", invoice_id: "bill", issued_on: "date of the bill", last_four: "last four digits", merchant_account: "account at the payment provider",
  paid_on: "day of the payment", payment_method_id: "card or bank account", payment_ref: "reference of the payment", period_from: "first day it pays for", period_to: "last day it pays for", body: "note", value: "value",
};
export const files: Record<string, string> = {
  clubs: "clubs", people: "people", companies: "companies", old_ids: "old numbers", contacts: "contacts", households: "households", household_members: "household members", relationships: "relationships",
  plans: "plans", memberships: "memberships", price_changes: "price changes", membership_payers: "shared bills", membership_people: "membership people", freezes: "freezes", payment_methods: "payment", balances: "balances", invoices: "old bills", payments: "old payments",
  notes: "notes", class_types: "class types", rooms: "rooms", coaches: "coaches", class_series: "weekly times", class_sessions: "classes", class_bookings: "bookings",
};
const the = (column: string) => `the ${columns[column] ?? column.replaceAll("_", " ")}`;
const file = (name: string) => `the ${files[name.trim()] ?? name.replaceAll("_", " ")} file`;
const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);
/** Choices such as "monthly, off_peak" as "monthly or off peak". */
const either = (list: string) => list.replaceAll("_", " ").replace(/, ([^,]*)$/, " or $1");
/** A row by what the old system calls it. One cause of many rows has "..." in its place. */
const called = (id: string) => (id === "..." ? "" : /\d/.test(id) ? `, number ${id},` : `, "${id}",`);
const twice = (column: string, line: string) => `${capital(the(column))} is on line ${line} too. Keep one of the two rows.`;

type Say = string | ((...said: string[]) => string);

/**
 * Every reason a row can be refused or needs a look, as Harbor writes it, and what a club reads. `{}` is what
 * changes from row to row. In the first list the name of a column stands before the reason.
 */
const ofColumns: [string, Say][] = [
  ['points at "{}", which is not in {}.csv or was refused there', (c, id, f) => `${capital(the(c!))}${called(id!)} is not in ${file(f!)}, or that row was refused too.`],
  ["points at a row in {}.csv that was refused", (c, f) => `${capital(the(c!))} is on a row of ${file(f!)} that was refused.`],
  ["points at something that is not in {}.csv or was refused there", (c, f) => `${capital(the(c!))} is not in ${file(f!)}, or that row was refused too.`],
  ["is not UTF-8 text. Save the file as CSV in UTF-8", (c) => `${capital(the(c!))} has letters Harbor cannot read. Save the spreadsheet as "CSV UTF-8" and send it again.`],
  ["is empty", (c) => `${capital(the(c!))} is missing.`],
  ["is not an id Harbor made. Use another source name in harbor.json for data from elsewhere", "This number was not made by Harbor. Give the files another name for the system they come from."],
  ["is used by an earlier row in this file", (c) => `${capital(the(c!))} is on an earlier row of this file too. Each row needs its own.`],
  ["is longer than {} characters", (c, most) => `${capital(the(c!))} is too long. It can have ${most} letters.`],
  ["holds a character that cannot be stored", (c) => `${capital(the(c!))} has a sign in it that cannot be stored. Type it again.`],
  ["is not a time with its zone, such as 2030-01-15T14:02:11Z", (c) => `${capital(the(c!))} is not a time Harbor can read. It needs the day, the time and the time zone, such as 2030-01-15T14:02:11Z.`],
  ["should be true or false", (c) => `${capital(the(c!))} should be true or false.`],
  ["is not a whole number", (c) => `${capital(the(c!))} should be a whole number.`],
  ["should be {} letters", (c, n) => `${capital(the(c!))} should be a code of ${n} letters.`],
  ["is not a time zone Harbor knows, such as America/New_York", (c) => `${capital(the(c!))} is not one Harbor knows. Write it like "America/New_York".`],
  ["should be one of {}", (c, list) => `${capital(the(c!))} should be ${either(list!)}.`],
  ["can hold only {}", (c, list) => `${capital(the(c!))} can only be ${either(list!)}.`],
  ["is before {}", (c, other) => (/\d/.test(other!) ? `${capital(the(c!))} is before ${other}. Look at the year.` : `${capital(the(c!))} is before ${the(other!)}.`)],
  ["is the same as in line {}. If it is one company, use one id for it everywhere", (_, line) => `Line ${line} has a company with the same name. If it is one company, give it one number everywhere.`],
  ["is more than 365", (c) => `${capital(the(c!))} can be 365 at most.`],
  ["is needed when pays is {}", (c, pays) => `${capital(the(c!))} is missing. This row says that somebody pays by ${pays}.`],
  ["should be empty when pays is rest. That is for the whole time", "Whoever pays the rest pays it for the whole time, so this row can have no first or last day."],
  ["should be empty when pays is {}", (c, pays) => `This row says that somebody pays by ${pays}, so ${the(c!)} should be empty.`],
  ["should be above zero", (c) => `${capital(the(c!))} should be more than zero.`],
  ["is already used in another line for the same system", "Another line gives the same old number to somebody. A number can belong to one person only."],
  ["is already used in line {} for the same system", (_, line) => `Line ${line} gives the same old number to somebody. A number can belong to one person only.`],
  ["should be empty for an address. Use line1, city and the rest", "The address is in the wrong place. Its street, city and postal code each have a column of their own."],
  ["and city are both empty", "The address has no street and no city."],
  ["is not an email address", "This is not an email address."],
  ["is not a phone number", "This is not a phone number."],
  ["is already in this household in another line", "Another line puts the same person in this household. Keep one of the two rows."],
  ["is already in this household in line {}", (_, line) => `Line ${line} puts the same person in this household. Keep one of the two rows.`],
  ["is the same person as from_person_id", "This row ties a person to themselves. It needs two people."],
  ["is needed when the state is ended", "The membership has ended, and its last day is missing."],
  ["is below zero. What a payer has in credit goes in balances.csv", (c) => `${capital(the(c!))} is below zero. What a payer has in credit goes in ${file("balances")}.`],
  ["is below zero. Money given back goes in refunded, on the row of the payment", (c) => `${capital(the(c!))} is below zero. Money given back goes on the row of its payment, as ${the("refunded")}.`],
  ["should be between zero and the amount", (c) => `${capital(the(c!))} should be between zero and the whole amount.`],
  ["is only possible for a payment that was paid", "This row has money given back for a payment that was never paid."],
  ["is needed together with {}", (c, other) => `${capital(the(c!))} is missing. This row has ${the(other!)}, and it needs both.`],
  ["should be four digits", (c) => `${capital(the(c!))} should be four digits.`],
  ["is below zero", (c) => `${capital(the(c!))} is below zero.`],
  ["is already covered by this membership in another line", "Another line has the same person on this membership. Keep one of the two rows."],
  ["is already covered by this membership in line {}", (_, line) => `Line ${line} has the same person on this membership. Keep one of the two rows.`],
  ["should be at least 1", (c) => `${capital(the(c!))} should be at least 1.`],
  ["seems to hold a card number. Harbor never takes one. Use your payment provider's reference", "This looks like a full card number. Harbor never takes one. Send the reference of your payment provider in its place."],
  ["seems to hold a card number. Remove it from the note", "There seems to be a card number in this note. Take it out of the note."],
  ["is already used in line {}. One payment is one row, with what was given back in refunded", (_, line) => `Line ${line} has the same payment. One payment is one row, with what was given back on it.`],
  ["is already used in another line. One payment is one row, with what was given back in refunded", "Another line has the same payment. One payment is one row, with what was given back on it."],
  ["is already used in another line", (c) => `${capital(the(c!))} is on another line too. Keep one of the two rows.`],
  ["is already used in line {}", (c, line) => twice(c!, line!)],
  ["already has a balance at this club in another line. Add them into one row", "Another line has a balance for the same payer at this club. Add the two into one row."],
  ["already has a balance at this club in line {}. Add them into one row", (_, line) => `Line ${line} has a balance for the same payer at this club. Add the two into one row.`],
  ["should be a time such as 18:30", (c) => `${capital(the(c!))} should be a time such as 18:30.`],
  ["should be from {} to {}", (c, least, most) => `${capital(the(c!))} should be from ${least} to ${most}.`],
  ["is already booked into this class in another line", "Another line books the same person into this class. Keep one of the two rows."],
  ["is already booked into this class in line {}", (_, line) => `Line ${line} books the same person into this class. Keep one of the two rows.`],
  ["and {} are both filled. One of them pays", "This row names a person and a company. Only one of them can pay."],
  ["is not a percent. Write it like 33.3333, with no sign", (c) => `${capital(the(c!))} is not a percent Harbor can read. Write it like 33.3333, without a percent sign.`],
  ["has more than 4 decimals", (c) => `${capital(the(c!))} can have four digits after the point at most.`],
  ["should be above 0 and up to 100", (c) => `${capital(the(c!))} should be more than 0 and not more than 100.`],
  ["is not an amount. Write it like 129.00, with no symbol and no commas", (c) => `${capital(the(c!))} is not one Harbor can read. Write it like 129.00, without commas.`],
  ["has more decimal places than {} allows ({})", (c, currency, places) => `${capital(the(c!))} has too many digits after the point. ${currency} has ${places === "0" ? "none" : places}.`],
  ["is not a date like 2030-01-31", (c) => `${capital(the(c!))} is not a date Harbor can read. Write it with the year first, like 2030-01-31.`],
];

const shared = "Say who pays how much in the shared bills file.";
const whole: [string, Say][] = [
  ["This file is not part of the format and was ignored.", "Harbor has no use for this file, so it was left out."],
  ["The heading row could not be read. Save the file as CSV in UTF-8.", 'The first line of this file could not be read. Save the spreadsheet as "CSV UTF-8" and send it again.'],
  ["The column {} appears twice.", (c) => `This file has ${the(c!)} in two columns, so none of its rows can be loaded. Take one of them out.`],
  ['The column "{}" is not part of the format and was ignored.', (c) => `Harbor has no use for the column "${c}", so it was left out.`],
  ["The column {} is missing, so no row in this file can be loaded.", (c) => `This file has no column for ${the(c!)}, so none of its rows can be loaded.`],
  ["The file could not be read past this line.", "Harbor could not read the file any further than this line. Look at the line, or export the file again."],
  ["This line has {} values and the heading has {}. A value with a comma in it needs quotes.", (has, needs) => `This line has ${has} columns and the first line has ${needs}. Most often a comma inside a name or a note is the cause.`],
  ["This line does not have as many values as the heading. A value with a comma in it needs quotes.", "This line has more or fewer columns than the first line. Most often a comma inside a name or a note is the cause."],
  ["Line {} is already the primary {} for this person, so this one was loaded as an extra.", (line, kind) => `Line ${line} is the main ${kind} of this person already, so this one was added as another.`],
  ["Line {} is already the default for this payer and club, so this one was loaded as an extra.", (line) => `Line ${line} is the one to charge for this payer already, so this one was added as another.`],
  ["Another line is about the same and does not agree, so neither is loaded. Keep the one that is right.", "Another line is about the same and says something else, so neither came in. Keep the one that is right."],
  ["Line {} is about the same and does not agree, so neither is loaded. Keep the one that is right.", (line) => `Line ${line} is about the same and says something else, so neither came in. Keep the one that is right.`],
  ["Several ways to pay are marked as the default of this payer at this club, so none of them is. Choose one before the switch.", "Several cards or bank accounts of this payer are marked as the one to charge at this club, so none of them is. Choose one before the switch."],
  ["Line {} is in {} and the membership is in {}.", (line, one, other) => `Line ${line} is in ${one} and the membership is in ${other}.`],
  ["Two rows pay the rest, in lines {} and {}. Only one can.", (a, b) => `Lines ${a} and ${b} both say that somebody pays the rest. Only one can.`],
  ["The same payer is in lines {} and {} for the same days. Make them one row.", (a, b) => `Lines ${a} and ${b} have the same payer for the same days. Make them one row.`],
  ["On {} the parts come to {} and the price is {}. The last to pay pays less.", (on, parts, price) => `On ${on} the parts come to ${parts} and the price is ${price}. The last to pay pays less.`],
  ["On {} the parts come to {} and the price is {}. Say who pays the other {} with a row that pays rest.", (on, parts, price, left) => `On ${on} the parts come to ${parts} and the price is ${price}. Add a row for whoever pays the other ${left}.`],
  ["There are several rows for one membership, and {}.", (why) => `There are several rows for one membership, and ${why}.`],
  ["The file has several rows for this membership, and {}. Harbor does not choose between them. Keep one row, and name everybody who pays in membership_payers.csv.", (why) => `The file has several rows for this membership, and ${why}. Harbor does not choose between them. Keep one row, and name everybody who pays in the shared bills file.`],
  ["membership_payers.csv could not be read in full, so nobody knows whether others pay for it too.", "The shared bills file could not be read to its end, so nobody knows whether others pay for this membership too."],
  ["A row about who pays for it was refused in membership_payers.csv.", "A row of the shared bills file about this membership was refused."],
  ["The rows in membership_payers.csv do not settle who pays how much.", "The rows of the shared bills file do not settle who pays how much."],
  ["Others paid a part of these when they were loaded before, and membership_payers.csv says nothing about them now: {}. Harbor keeps the parts as they are. To end one, send its rows with a last day.", (which) => `Others paid a part of these memberships before, and the shared bills file does not name them any more: ${which}. Harbor keeps the parts as they are. To end one, send its row again with a last day.`],
  ["Somebody shared the bill of these in Harbor, and the files name one payer: {}. Harbor keeps the parts as they are.", (which) => `The bill of these memberships was shared in Harbor, and the files name only one payer: ${which}. Harbor keeps the parts as they are.`],
  ["Payments or invoices show that somebody else pays a part of these: {}. Say who pays how much in membership_payers.csv.", (which) => `Payments or bills show that somebody else pays a part of these memberships: ${which}. ${shared}`],
  ["The membership is not in this folder, or was refused. Send a membership and everybody who pays for it together.", "The membership is not in these files, or its row was refused. Send a membership together with everybody who pays for it."],
  ["The payer of these is in no list: {}. If a company pays them, name it in companies.csv. If a person does, add them to people.csv.", (which) => `Nobody can tell who pays for these memberships: ${which}. If it is a company, add it to the companies file. If it is a person, add them to the people file.`],
  ["{} pays part of membership {} and has no way to pay at its club in payment_methods.csv.", (who, which) => `Number ${who} pays a part of membership ${which}, and no card or bank account came for them at this club.`],
  ["relationships.csv names another payer for somebody on these: {}. Harbor bills payer_person_id for all of it. If they share the price, say so in membership_payers.csv.", (which) => `The relationships file names another payer for somebody on these memberships: ${which}. Harbor bills the person who pays by the memberships file for all of it. If they share the price, say so in the shared bills file.`],
  ['"{}" may be the same company as "{}" in line {}. Harbor keeps two. If they are one, give both the same id in the old system.', (one, other, line) => `"${one}" may be the same company as "${other}" in line ${line}. Harbor keeps both. If they are one, give them the same number in the old system.`],
  ["billed_through is empty, so Harbor cannot know which days were paid. Send the last day your current system billed for this membership, or never if nobody was ever billed for it.", 'The last day billed is missing, so Harbor cannot know which days were paid. Send the last day your current system billed for this membership, or the word "never" if nobody was ever billed for it.'],
  ["billed_through says never, but {}. If {} was billed for it, send the last day of that. If not, somebody has to say so on the page of this import.", (but, payer) => `The file says that nobody was ever billed for this membership, but ${but}. If ${payer} was billed for it, send the last day of that. If not, a person has to say so on the page of this import.`],
  ["billed_through says never, and nobody has said that this is right.", "The file says that nobody was ever billed for this membership, and no person has said that this is right."],
  ["These have ended and do not say up to which day they were billed: {}. Harbor takes them as billed to their last day. What is still owed for them belongs in balances.csv.", (which) => `These memberships have ended, and the file does not say up to which day they were billed: ${which}. Harbor takes them as billed to their last day. What is still owed for them belongs in the balances file.`],
  ["This was another class or club before. Send the new one under an id of its own.", "This number belonged to another class or club before. Give the new one a number of its own."],
  ["Harbor has taken this pattern over, so it is not copied any more.", "Harbor runs this weekly time now, so it is not copied any more."],
  ["This person is already booked into this session.", "This person is already booked into this class."],
  ["Harbor could not store one of the values in this row.", "Harbor could not store something in this row. Look for a number or a date that cannot be right."],
  ["This row breaks a rule Harbor keeps ({}).", "This row does not fit with what is in Harbor already. Open the member in Harbor and compare."],
];

const parts = (text: string) => text.split("{}").map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("(.*?)");
const known: [RegExp, Say][] = [
  ...ofColumns.map(([text, say]): [RegExp, Say] => [new RegExp(`^([a-z][a-z0-9_]*) ${parts(text)}\\.$`, "s"), say]),
  ...whole.map(([text, say]): [RegExp, Say] => [new RegExp(`^${parts(text)}$`, "s"), say]),
];
// What is wrong with the payers of a membership ends with who they are.
const payers = /^(.*?)\.?(?:, in membership_payers\.csv\.)? (Nobody is billed for it until this is settled\. .*)$/s;

/** The sentence for a reason, or nothing when there is none for it yet. */
export function sentence(text: string): string | undefined {
  const more = payers.exec(text);
  if (more) {
    const first = sentence(`${more[1]}.`);
    return first && `${first} ${local(more[2]!)}`;
  }
  for (const [is, say] of known) {
    const said = is.exec(text)?.slice(1);
    if (said) return typeof say === "string" ? say : say(...said.map(local));
  }
  return undefined;
}

/** What is wrong with a row, in words a club uses. Other reasons are sentences for people already. */
export const plainly = (text: string) => sentence(text) ?? local(text);

/** The column a reason is about, for whoever makes the files. */
export const columnOf = (text: string) => /^([a-z][a-z0-9_]*) (?:is|and|has|can|points|should|seems|already|holds) /.exec(text)?.[1];
