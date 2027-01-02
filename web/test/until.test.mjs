import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { until } from "../src/pages/member/days.ts";

const NY = "America/New_York";
/** What is said on Friday the 18th, 10 in the morning in New York. */
mock.timers.enable({ apis: ["Date"], now: Date.parse("2030-01-18T15:00:00Z") });
const at = (when, zone = NY) => until(when, zone).replace(/\s/g, " ");

test("the last moment to cancel is said the way a person says it", () => {
  assert.equal(at("2030-01-19T02:00:00Z"), "9:00 PM today");
  assert.equal(at("2030-01-19T14:30:00Z"), "9:30 AM tomorrow");
  assert.equal(at("2030-01-21T02:00:00Z"), "Sunday, 9:00 PM");
  assert.equal(at("2030-02-03T02:00:00Z"), "Saturday, February 2, 9:00 PM");
});

test("midnight belongs to the day that ends with it", () => {
  assert.equal(at("2030-01-19T05:00:00Z"), "midnight tonight");
  assert.equal(at("2030-01-20T05:00:00Z"), "the end of tomorrow");
  assert.equal(at("2030-01-21T05:00:00Z"), "the end of Sunday");
});

test("the day is the one at the club, wherever the reader is", () => {
  assert.equal(at("2030-01-19T02:00:00Z", "Europe/Berlin"), "3:00 AM tomorrow");
  assert.equal(at("2030-01-18T23:00:00Z", "Europe/Berlin"), "midnight tonight");
});
