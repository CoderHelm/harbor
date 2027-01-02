import assert from "node:assert/strict";
import { test } from "node:test";
import { build, whole } from "../build.mjs";
import { reachable, worlds } from "../lib/reach.mjs";
import { where } from "../lib/where.mjs";

const release = { version: "v1.2.3", program: "a".repeat(64) };
const [short, long] = [build(release), whole(release)];
/** What AWS makes where these conditions are true. */
const made = (t, yes) => {
  const parts = (all) => Object.fromEntries(Object.entries(all).filter(([, p]) => !p.Condition || yes.has(p.Condition)).map(([id, p]) => [id, where(p, ...yes)]));
  return { ...t, Resources: parts(t.Resources), Outputs: parts(t.Outputs) };
};

test("leaving out what nobody gets changes nothing for a club, a demo or a server with many teams", () => {
  const kinds = { club: 0, demo: 0, teams: 0 };
  for (const yes of worlds(long)) {
    assert.deepEqual(made(short, yes), made(long, yes), [...yes].join());
    if (yes.has("IsForAClub")) kinds.club++;
    if (yes.has("IsDemo") && yes.has("HoldsOne")) kinds.demo++;
    if (yes.has("HoldsMany") && !yes.has("IsDemo")) kinds.teams++;
  }
  for (const [kind, n] of Object.entries(kinds)) assert.ok(n > 100, `${kind}: ${n}`);
});

test("a choice that is settled already is left out, and any other is kept", () => {
  const is = (value) => ({ "Fn::Equals": [{ Ref: "Kind" }, value] }), when = (name, yes, no) => ({ "Fn::If": [name, yes, no] });
  const nothing = { Ref: "AWS::NoValue" };
  const t = {
    Conditions: { A: is("a"), B: is("b"), Either: { "Fn::Or": [{ Condition: "A" }, { Condition: "B" }] } },
    Resources: {
      Always: { Properties: { X: when("A", 1, 2), Y: when("A", when("B", 1, 2), 3), Z: when("A", 1, nothing) } },
      OnlyA: { Condition: "A", Properties: { X: when("A", 1, 2), Y: [when("B", 1, nothing), 4], Z: when("B", 1, nothing) } },
      OnlyEither: { Condition: "Either", Properties: { X: when("A", 1, when("B", 2, 3)) } },
    },
    Outputs: {},
  };
  assert.deepEqual(reachable(t).Resources, {
    Always: { Properties: { X: when("A", 1, 2), Y: when("A", 2, 3), Z: when("A", 1, nothing) } },
    OnlyA: { Condition: "A", Properties: { X: 1, Y: [4] } },
    OnlyEither: { Condition: "Either", Properties: { X: when("A", 1, 2) } },
  });
});
