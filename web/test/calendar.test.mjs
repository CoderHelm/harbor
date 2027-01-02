import assert from "node:assert/strict";
import { test } from "node:test";
import { asDate } from "../src/pages/member/calendar.ts";

const its = { id: "b1", name: "Row 45, early; loft", starts_at: "2030-01-18T11:30:00Z", ends_at: "2030-01-18T12:15:00Z" };
const unfold = (file) => file.replace(/\r\n /g, "").split("\r\n");

test("a booked class is a date that a calendar can read", () => {
  const lines = unfold(asDate(its, "Rowing Loft, Tidewater Harbour", Date.parse("2030-01-01T00:00:00Z")));
  assert.deepEqual(lines, [
    "BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Harbor//Member//EN", "BEGIN:VEVENT", "UID:b1@harbor", "DTSTAMP:20300101T000000Z", "DTSTART:20300118T113000Z", "DTEND:20300118T121500Z",
    "SUMMARY:Row 45\\, early\\; loft", "LOCATION:Rowing Loft\\, Tidewater Harbour", "END:VEVENT", "END:VCALENDAR", "",
  ]);
});

test("a long name is folded by bytes and never inside a letter", () => {
  const name = "Frühschwimmen für Anfängerinnen und Anfänger im großen Becken über die ganze Länge", file = asDate({ ...its, name }, "");
  assert.ok(file.split("\r\n").every((l) => new TextEncoder().encode(l).length <= 75));
  assert.ok(unfold(file).includes(`SUMMARY:${name}`));
  assert.ok(!file.includes("LOCATION"));
});
