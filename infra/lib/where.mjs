const NONE = "AWS::NoValue";
/** What is left of a value on an install where these conditions are true. */
export const where = (value, ...yes) => {
  if (Array.isArray(value)) return value.map((v) => where(v, ...yes)).filter((v) => v !== undefined);
  if (!value || typeof value !== "object") return value;
  if (value.Ref === NONE) return undefined;
  if (value["Fn::If"]) return where(value["Fn::If"][yes.includes(value["Fn::If"][0]) ? 1 : 2], ...yes);
  return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, where(v, ...yes)]).filter(([, v]) => v !== undefined));
};
