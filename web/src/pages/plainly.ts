// The names of the import format as a person would say them. The spreadsheet of refused rows keeps the names.
const columns: Record<string, string> = {
  id: "number", as_of: "day of the balance", at_time: "time", bill_email: "email for bills", billed_through: "last day billed", billing_cadence: "how often it is billed",
  birth_date: "birth date", booked_at: "time of the booking", cancel_reason: "reason for leaving", class_type_id: "type of class", club_id: "club", coach_id: "coach",
  commitment_ends_on: "end of the commitment", commitment_months: "months of commitment", company_id: "company", contact_email: "email of the contact", contact_name: "name of the contact",
  ends_on: "last day", expires_on: "day it expires", first_name: "first name", from_person_id: "first person", home_club_id: "home club", household_id: "household",
  is_default: "one to charge", is_primary: "main one", joined_on: "day they joined", last_name: "last name", left_on: "day they left", line1: "first line of the address", line2: "second line of the address",
  membership_id: "membership", notice_days: "days of notice", payer_company_id: "company that pays", payer_person_id: "payer", payer_ref: "payer's reference", people_covered: "number of people covered",
  person_id: "person", plan_id: "plan", po_number: "order number", postal_code: "postal code", preferred_name: "preferred name", primary_person_id: "main person", room_id: "room",
  series_date: "date in the weekly time", series_id: "weekly time", session_id: "class", starts_at: "start", starts_on: "first day", tax_number: "tax number", terms_days: "days to pay",
  time_zone: "time zone", to_person_id: "second person", token_ref: "payment reference", written_at: "time it was written", body: "note", value: "value",
};
const files: Record<string, string> = {
  clubs: "clubs", people: "people", companies: "companies", old_ids: "old numbers", contacts: "contacts", households: "households", household_members: "members of households", relationships: "relationships",
  plans: "plans", memberships: "memberships", price_changes: "price changes", membership_payers: "shared bills", membership_people: "people on a membership", freezes: "freezes", payment_methods: "ways to pay", balances: "balances",
  notes: "notes", class_types: "types of class", rooms: "rooms", coaches: "coaches", class_series: "weekly times", class_sessions: "classes", class_bookings: "bookings",
};
const the = (column: string) => `the ${columns[column] ?? column.replaceAll("_", " ")}`;
const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** What is wrong with a row, without the names of columns and files. */
export function plainly(text: string) {
  const link = /^([a-z0-9_]+) points at "(.*)", which is not in ([a-z_]+)\.csv or was refused there\.$/.exec(text);
  if (link) return `${capital(the(link[1]!))} ${link[2]} is not in the file of ${files[link[3]!] ?? link[3]}, or was refused there.`;
  const first = /^([a-z0-9_]+) (?=is|should|has|holds|points|and|seems|says|can)/.exec(text);
  const rest = first ? text.slice(first[1]!.length) : text;
  // What a file says stands in quotes and stays as it is.
  const said = rest.replace(/"[^"]*"|\b[a-z][a-z0-9_]*(?:\.csv)?\b/g, (word) => {
    const file = files[word.replace(/\.csv$/, "")];
    if (word.endsWith(".csv")) return file ? `the file of ${file}` : word;
    return word.includes("_") && columns[word] ? the(word) : word;
  });
  return capital(first ? the(first[1]!) + said : said);
}
