import { mkdirSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { test } from "@playwright/test";

// Playwright empties this folder before every run, and only one worker can make a folder.
function folder() {
  const taken = join(test.info().project.outputDir, "taken");
  mkdirSync(taken, { recursive: true });
  return taken;
}

/** Takes somebody of the demo for one test alone. No other test of this run gets them, whichever worker it is in. */
export function claim(person: string) {
  const taken = folder();
  try {
    mkdirSync(join(taken, person));
    return true;
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === "EEXIST") return false;
    throw e;
  }
}

/** The first of these that belongs to a person no other test has, and fits. */
export async function own<T extends { person_id: string | null }>(all: T[], fits: (one: T) => boolean | Promise<boolean> = () => true) {
  for (const one of all) if (one.person_id && (await fits(one)) && claim(one.person_id)) return one;
  throw new Error("Every one that fits belongs to another test already.");
}

/** One person for all tests that only look, so that no test that changes somebody gets them. */
export async function toLookAt(find: () => Promise<string>) {
  const taken = folder(), mark = "looked-at-", found = readdirSync(taken).find((name) => name.startsWith(mark));
  if (found) return found.slice(mark.length);
  const person = await find();
  mkdirSync(join(taken, mark + person), { recursive: true });
  return person;
}
