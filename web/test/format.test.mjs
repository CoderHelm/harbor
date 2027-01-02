import assert from "node:assert/strict";
import { mock, test } from "node:test";

process.env.TZ = "America/New_York";
const { past, pastIn } = await import("../src/format.ts");
const at = (now, then) => { mock.timers.enable({ apis: ["Date"], now: new Date(now) }); try { then(); } finally { mock.timers.reset(); } };

test("just after midnight UTC on January 1, the year goes by the day at the club", () => at("2027-01-01T00:30:00Z", () => {
  // In New York it is still the evening of December 31, 2026.
  assert.match(pastIn("2027-01-01T00:10:00Z", "America/New_York"), /^Dec 31(?!.*2026)/);
  assert.match(pastIn("2026-01-01T00:10:00Z", "America/New_York"), /^Dec 31, 2025/);
  assert.match(pastIn("2026-01-02T00:10:00Z", "America/New_York"), /^Jan 1(?!.*2026)/);
  // In Madrid the year has begun, whatever the clock of this device says.
  assert.match(pastIn("2027-01-01T00:10:00Z", "Europe/Madrid"), /^Jan 1(?!.*2027)/);
  assert.match(pastIn("2026-01-01T00:10:00Z", "Europe/Madrid"), /^Jan 1, 2026/);
}));
test("a day has its year once it is more than twelve months ago", () => at("2027-01-02T17:00:00Z", () => {
  assert.equal(past("2026-11-22"), "Nov 22");
  assert.equal(past("2026-01-02"), "Jan 2, 2026");
}));
