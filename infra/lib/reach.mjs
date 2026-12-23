/**
 * Leaves out what no install can ever get. Parts of the template are written once and used in
 * several places, so a choice can sit where another condition has settled it already.
 */
const NONE = "AWS::NoValue";

/** Every way the conditions can come out, as the ones that are true. */
export function worlds({ Conditions: conditions }) {
  const asked = {};
  const look = (value) => {
    if (!value || typeof value !== "object") return;
    const equal = value["Fn::Equals"];
    if (equal) (asked[equal[0].Ref] ??= new Set()).add(equal[1]);
    else Object.values(value).forEach(look);
  };
  look(conditions);
  // Each setting is one of what the conditions ask for, or something else.
  let given = [{}];
  for (const [name, values] of Object.entries(asked)) given = given.flatMap((g) => [...values, undefined].map((v) => ({ ...g, [name]: v })));
  const holds = (c, g) => {
    if (c.Condition) return holds(conditions[c.Condition], g);
    if (c["Fn::Equals"]) return g[c["Fn::Equals"][0].Ref] === c["Fn::Equals"][1];
    if (c["Fn::Not"]) return !holds(c["Fn::Not"][0], g);
    if (c["Fn::And"]) return c["Fn::And"].every((x) => holds(x, g));
    if (c["Fn::Or"]) return c["Fn::Or"].some((x) => holds(x, g));
    throw new Error(`This condition is not known here: ${JSON.stringify(c)}`);
  };
  const found = new Map();
  for (const g of given) {
    const yes = Object.keys(conditions).filter((name) => holds(conditions[name], g));
    found.set(yes.join(), new Set(yes));
  }
  return [...found.values()];
}

export function reachable(template) {
  const settle = (value, left) => {
    if (Array.isArray(value)) return value.map((v) => settle(v, left)).filter((v) => v !== undefined);
    if (!value || typeof value !== "object") return value;
    if (value["Fn::If"]) {
      const [name, yes, no] = value["Fn::If"];
      const [on, off] = [left.filter((w) => w.has(name)), left.filter((w) => !w.has(name))];
      if (on.length && off.length) return { "Fn::If": [name, settle(yes, on) ?? { Ref: NONE }, settle(no, off) ?? { Ref: NONE }] };
      const one = on.length ? yes : no;
      return one.Ref === NONE ? undefined : settle(one, left);
    }
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, settle(v, left)]).filter(([, v]) => v !== undefined));
  };
  const all = worlds(template);
  const each = (parts) => Object.fromEntries(Object.entries(parts).map(([id, part]) => [id, settle(part, part.Condition ? all.filter((w) => w.has(part.Condition)) : all)]));
  return { ...template, Resources: each(template.Resources), Outputs: each(template.Outputs) };
}
