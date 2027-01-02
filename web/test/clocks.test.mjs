import assert from "node:assert/strict";
import { globSync, readFileSync } from "node:fs";
import test from "node:test";

// The clock of the reader is right only where no single club is meant. Everything else is told by `useClock` and `useDay`.
const reads = {
  "src/pages/activity.tsx": "everything that was done, over all clubs",
  "src/pages/content/going.tsx": "a release can be for every club",
  "src/pages/demo.tsx": "when this copy ends for whoever tries it",
  "src/pages/desk/common.tsx": "where no zone is given",
  "src/pages/desk/sign.tsx": "whoever signs, on their own device",
  "src/pages/desk/webhooks.tsx": "a webhook is for the whole organization",
  "src/pages/front.tsx": "when the whole organization is deleted",
  "src/pages/moving/connect.tsx": "a connection can bring in several clubs",
  "src/pages/moving/database.tsx": "a connection can bring in several clubs",
  "src/pages/moving/files.tsx": "a delivery can hold several clubs",
  "src/pages/moving/use.ts": "a connection can bring in several clubs",
  "src/pages/reports/attendance.tsx": "when the page was brought up to date",
  "src/pages/reports/coaches.tsx": "when the page was brought up to date",
  "src/pages/reports/members.tsx": "when the page was brought up to date",
  "src/pages/reports/overview.tsx": "when the page was brought up to date",
  "src/pages/reports/staying.tsx": "when the page was brought up to date",
  "src/pages/schedule/coach-card.tsx": "when a coach agreed",
  "src/pages/settings/door.tsx": "from when somebody can sign in with a passkey",
  "src/pages/settings/help.tsx": "help for the whole organization",
  "src/pages/settings/keys.tsx": "a key belongs to no club",
  "src/pages/settings/parts.tsx": "sign ins",
  "src/pages/settings/passkeys.tsx": "a passkey belongs to a person",
  "src/pages/settings/rule.tsx": "the rules for signing in",
  "src/pages/settings/users.tsx": "when somebody on the staff was invited, who may work at several clubs",
  "src/ui/page.tsx": "when the page was brought up to date",
};
const own = /import \{([^}]*)\} from "[./]*\/format"/;

test("only what belongs to no single club goes by the clock of the reader", () => {
  const found = globSync("src/**/*.{ts,tsx}").filter((file) => own.exec(readFileSync(file, "utf8"))?.[1].split(",").some((name) => ["clock", "dayOf", "moment", "today"].includes(name.trim())));
  assert.deepEqual(found.toSorted(), Object.keys(reads).toSorted());
});

test("a browser's own rules of time zones are asked in one place only", () => {
  const asks = (file) => readFileSync(file, "utf8").split("\n").some((line) => /(?<!\.)\btimeZone(: (?!"UTC"|zone && "UTC"|utc \? undefined : "UTC")| \}|, )/.test(line));
  // `format.ts` passes on UTC, or nothing for the clock of the reader.
  assert.deepEqual(globSync("src/**/*.{ts,tsx}").filter(asks).toSorted(), ["src/format.ts", "src/zone.ts"]);
});
