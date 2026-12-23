import type { Schemas } from "../../api";

export type Ask = Schemas["PrivacyRequest"];
export const kinds: Record<string, string> = { copy: "Copy of their data", correct: "Correction", erase: "Erase their data", restrict: "Stop using their data", object: "Objection", consent: "Consent taken back", complaint: "Complaint" };
export const ways: Record<string, string> = { email: "Email", letter: "Letter", phone: "Phone", desk: "At the desk", own_page: "Their own page" };
export const states: Record<string, string> = { open: "Open", done: "Done", refused: "Refused" };
export const nameOf = (r: Ask) => r.person ?? r.asker ?? "Unknown";
export const goesOn: [string, string][] = [["billing", "Billing"], ["entry", "Coming in"], ["classes", "Booking classes"]];
