/** Reads a policy the way AWS does. */
const unread = (op) => { throw new Error(`infra/lib/may.mjs cannot read the condition ${op} yet.`); };
const like = (pattern, text) => new RegExp(`^${pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replaceAll("*", ".*").replaceAll("?", ".")}$`).test(text);
const list = (v) => [v].flat();
const holds = {
  StringEquals: (has, want) => has !== undefined && list(has).some((h) => want.includes(h)), StringNotEquals: (has, want) => !list(has).some((h) => want.includes(h)),
  StringLike: (has, want) => has !== undefined && list(has).some((h) => want.some((w) => like(w, h))), "ForAllValues:StringLike": (has, want) => list(has ?? []).every((h) => want.some((w) => like(w, h))),
  // Without the key there is no value that could be another one, so this holds. That is how AWS reads it.
  "ForAllValues:StringNotEquals": (has, want) => list(has ?? []).every((h) => !want.includes(h)),
  Bool: (has, want) => String(has) === want[0], Null: (has, want) => String(has === undefined) === want[0],
};
holds.ArnLike = holds.ArnEquals = holds.StringLike;
holds.ArnNotEquals = (has, want) => !holds.ArnEquals(has, want);
const names = (actions, action) => list(actions).some((a) => like(a.toLowerCase(), action.toLowerCase()));
const covers = (s, action, resource, has) => (s.NotAction ? !names(s.NotAction, action) : names(s.Action, action)) && list(s.Resource).some((r) => like(r, resource))
  && Object.entries(s.Condition ?? {}).every(([op, keys]) => Object.entries(keys).every(([key, want]) => (holds[op] ?? unread(op))(has[key], list(want))));
/** What AWS answers: a refusal wins, and then something has to allow it. */
export const may = (document, action, resource = "*", has = {}) => {
  const found = document.Statement.filter((s) => covers(s, action, resource, has));
  return found.length > 0 && found.every((s) => s.Effect === "Allow");
};
