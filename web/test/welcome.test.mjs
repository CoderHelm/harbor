import assert from "node:assert/strict";
import { test } from "node:test";
import { welcome } from "../src/pages/screens/look.ts";

const reads = (text, name) => welcome({ welcome: text }, name).join("");

test("the first name stands where the club put it", () => {
  assert.equal(reads(null, "June"), "Welcome, June");
  assert.equal(reads("Hi {first name}, good to see you", " June "), "Hi June, good to see you");
});

test("without a name the welcome reads on, and no comma is left behind", () => {
  for (const nobody of [null, undefined, "", " "]) {
    assert.equal(reads(null, nobody), "Welcome");
    assert.equal(reads("Good to see you, {first name}!", nobody), "Good to see you!");
    assert.equal(reads("Hi {first name}, good to see you", nobody), "Hi, good to see you");
    assert.equal(reads("{first name}, welcome back", nobody), "Welcome back");
    assert.equal(reads("{first name}", nobody), "Welcome");
  }
});

test("a welcome without a place for the name never holds one", () => assert.equal(reads("Good to see you", "June"), "Good to see you"));
