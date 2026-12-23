import assert from "node:assert/strict";
import { test } from "node:test";
import { type Words, english } from "../src/words.ts";
import { french } from "../src/words/fr.ts";
import { spanish } from "../src/words/es.ts";

/** The same in both languages. */
const alike = new Set(["club", "minutes", "price", "age", "plan", "contact", "coach", "places"]);
const given = ["Row 45", "June 3", "x"];

for (const [language, words] of Object.entries({ spanish, french }) as [string, Words][]) {
  test(`${language} says everything, with what it is given in it`, () => {
    assert.deepEqual(Object.keys(words).sort(), Object.keys(english).sort());
    for (const [key, own] of Object.entries(words)) {
      const ours = english[key as keyof Words] as unknown;
      if (typeof own === "function" && typeof ours === "function") {
        const numbers = /^(classes|minutes|placesLeft|covers|commitment|notice|freezeRule|waiting)$/.test(key);
        const values = numbers ? [7, 22] : given.slice(0, ours.length);
        const text = (own as (...all: unknown[]) => string)(...values), plain = (ours as (...all: unknown[]) => string)(...values);
        for (const value of values.slice(0, ours.length)) if (plain.includes(String(value))) assert.ok(text.includes(String(value)), `${key} leaves out ${value}`);
        if (!alike.has(key)) assert.notEqual(text, plain, key);
      } else if (typeof own === "object" && key !== "problems") {
        assert.deepEqual(Object.keys(own as object), Object.keys(ours as object), key);
      } else if (key !== "problems" && !alike.has(key)) assert.notEqual(own, ours, key);
    }
  });

  test(`${language}: a button is called by the words on it`, () => {
    for (const [seen, said] of [["book", words.bookNamed("a", "b")], ["joinWaitlist", words.joinWaitlistNamed("a", "b")], ["join", words.joinNamed("a")], ["cancel", words.cancelNamed("a", "b")], ["changeCard", words.changeCardNamed], ["edit", words.editContact], ["earlier", words.earlierWeek], ["later", words.laterWeek]] as const) {
      assert.ok(said.toLowerCase().includes(String(words[seen]).toLowerCase()), `${seen}: ${said}`);
    }
  });
}
