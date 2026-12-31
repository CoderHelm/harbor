import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { columns, files, plainly, sentence } from "../src/pages/plainly";

const read = (path: string) => readFileSync(new URL(`../../crates/${path}`, import.meta.url), "utf8").split("\n#[cfg(test)]\nmod tests")[0]!;

/** Every piece of text in a Rust file, with the code right before it. */
function texts(source: string) {
  const found: { text: string; before: string; line: number }[] = [];
  const next = /\/\/[^\n]*|'(?:\\.[^']*|[^\\'])'|"((?:\\[\s\S]|[^"\\])*)"/g;
  for (const m of source.matchAll(next)) {
    if (m[1] === undefined) continue;
    found.push({ text: m[1].replace(/\\\n\s*/g, "").replaceAll('\\"', '"').replaceAll("{{", "{").replaceAll("}}", "}"), before: source.slice(Math.max(0, m.index - 90), m.index), line: source.slice(0, m.index).split("\n").length });
  }
  return found;
}

/** Text that is no reason: parts of one that has a sentence, and what the files as a whole are told. */
const parts = [
  "memberships shared", "memberships shared in Harbor", "only changes", "billed through ", "last day ", "from ", "no last day", "payment_methods removed", "{column} {}.", "{column} {kind}.", "{column} {message}", "{amount} {currency}", "{} {currency}", "{} {}", "{} {} percent", "{} the rest",
  "they do not name the same payer", "they do not have the same price", "they do not have the same state and days", "; or ", ", and ", " or ", " and ", "On {on} the parts come to {} and the price is {}", "{what}: {all}", "{reason} {}", " and {} more", "{e}, in membership_payers.csv.", "{message}. The last to pay pays less.",
  "Nobody is billed for it until this is settled. The price is {price}. Who pays: {}.",
];
const keys = ["the day of the files", "memberships never billed", "memberships billed before"], reached = ["an earlier import or Harbor itself has days that were billed", "the membership began on {starts}"];
const aboutAll = /harbor\.json|There are no data files|This folder uses version/;
const values: Record<string, string> = { "{to}": "people", "{from}": "starts_on", "{goes_with}": "amount", "{pays}": "amount", "{name}": "birth_date", "{max}": "200", "{earlier}": "4", "{kind}": "email" };
/** A reason with something in each of its places. */
const filled = (text: string) => text.replace(/\{\w*\}/g, (hole) => values[hole] ?? "7");

/** Words that only whoever makes the files knows. What a file says stands in quotes. */
const technical = (text: string) => /[a-z]_[a-z]|\.csv|\.json|\bid\b|UTF-8|\{|undefined/.test(text.replace(/"[^"]*"/g, ""));

function without(path: string, reasons: { text: string; line: number }[]) {
  return reasons.filter(({ text }) => { const said = sentence(text); return !said || technical(said); }).map((r) => `${path}:${r.line} has no sentence in src/pages/plainly.ts for: ${r.text}`);
}

test("every reason the check gives has a sentence for people", () => {
  for (const path of ["harbor-core/src/check.rs", "harbor-core/src/shares.rs", "harbor-core/src/shares/billed.rs"]) {
    const reasons = texts(read(path)).filter((t) => /[a-z]/i.test(t.text) && t.text.includes(" ") && ![...parts, ...keys, ...reached].includes(t.text) && !aboutAll.test(t.text))
      // A reason about one column is written without its name.
      .map(({ text, line }) => ({ line, text: filled(text.replace(/^\{\} (?=points at)/, "")) })).map((t) => ({ ...t, text: /^[a-z]+ /.test(t.text) ? `birth_date ${t.text.replace(/\.$/, "")}.` : t.text }))
      .map((t) => ({ ...t, text: /[.]$/.test(t.text) ? t.text : `${t.text}.` }));
    expect(reasons.length).toBeGreaterThan(4);
    expect(without(path, reasons)).toEqual([]);
  }
});

test("an amount that cannot be read has a sentence for people", () => {
  const path = "harbor-core/src/money.rs";
  const reasons = texts(read(path)).filter((t) => /Err\((?:format!\()?$/.test(t.before)).map(({ text, line }) => ({ line, text: `amount ${filled(text)}.` }));
  expect(reasons.length).toBe(2);
  expect(without(path, reasons)).toEqual([]);
});

test("a reason found while loading is a sentence, or has one", () => {
  const path = "harbor-server/src/imports.rs", source = read(path);
  const from = source.indexOf("fn refusal("), to = source.indexOf("fn save_problems(");
  expect(from).toBeGreaterThan(0);
  expect(to).toBeGreaterThan(from);
  const about = texts(source.slice(from, to)).filter((t) => t.text.includes(" ") && !/(?:query\w*(?:::<[^(]*>)?|fixed|Protocol|Error::\w+)\((?:\s*(?:fixed|format!)\()*\s*$/.test(t.before) && !/^\s*(SELECT|INSERT|UPDATE|DELETE|WITH)\b/.test(t.text));
  const wrong = about.filter(({ text }) => { const said = plainly(filled(text)); return technical(said); }).map((t) => t.text);
  expect(about.length).toBeGreaterThan(10);
  expect(wrong).toEqual([]);
  const link = source.match(/"\{\} (points at a row in \{to\}\.csv that was refused)\."/);
  expect(sentence(`plan_id ${link![1]!.replace("{to}", "plans")}.`)).toBe("The plan is on a row of the plans file that was refused.");
});

test("a reason about a class is a sentence, or has one", () => {
  const all = ["harbor-server/src/schedule/outside.rs", "harbor-server/src/moves/classes.rs"].flatMap((path) => texts(read(path))).filter((t) => /Error::(?:conflict|invalid|told)\((?:\s*"\w+",)?\s*(?:format!\(\s*)?$/i.test(t.before) && t.text.includes(" "));
  expect(all.length).toBeGreaterThan(3);
  expect(all.map((t) => plainly(filled(t.text))).filter((said) => technical(said) || /\b(?:pattern|session)\b/.test(said))).toEqual([]);
});

test("every file and column of the import has a name people use", () => {
  const format = read("harbor-core/src/format.rs");
  const named = [...format.matchAll(/\bname: "([a-z_0-9]+)"/g)].map((m) => m[1]!), held = [...format.matchAll(/\b(?:must|may)\(\s*"([a-z_0-9]+)"/g)].map((m) => m[1]!);
  expect(named.length).toBeGreaterThan(15);
  expect(held.length).toBeGreaterThan(60);
  expect(named.filter((n) => !files[n])).toEqual([]);
  expect(held.filter((c) => c.includes("_") && !columns[c])).toEqual([]);
});

test("what is wrong with the payers of a membership says who they are", () => {
  const said = plainly("Two rows pay the rest, in lines 3 and 4. Only one can, in membership_payers.csv. Nobody is billed for it until this is settled. The price is 100.00 USD. Who pays: 7 the rest, 9 the rest.");
  expect(said).toBe("Lines 3 and 4 both say that somebody pays the rest. Only one can. Nobody is billed for it until this is settled. The price is $100.00. Who pays: 7 the rest, 9 the rest.");
  expect(plainly("On 2030-01-01 the parts come to 90.00 USD and the price is 80.00 USD. The last to pay pays less.")).toContain("$90.00 and the price is $80.00");
});

test("a reason reads like something a colleague would say", () => {
  expect(plainly('payer_person_id points at "1026", which is not in people.csv or was refused there.')).toBe("The person who pays, number 1026, is not in the people file, or that row was refused too.");
  expect(plainly("birth_date is not a date like 2030-01-31.")).toBe("The birth date is not a date Harbor can read. Write it with the year first, like 2030-01-31.");
  expect(plainly("birth_date is before 1900-01-01.")).toBe("The birth date is before Jan 1, 1900. Look at the year.");
  expect(plainly("Harbor charges the payers of this club.")).toBe("Harbor charges the payers of this club.");
});
