/**
 * What a deploy says. The repository is public, and so is the log of every run on GitHub.
 * There, numbers and names of the account are left out, whatever AWS puts into an error.
 */
const OF_THE_ACCOUNT = [
  [/\barn:aws[a-z-]*:[^\s"'<>,;)\]}]+/g, "(arn)"],
  [/\b[a-zA-Z0-9][\w.-]*\.(amazonaws\.com|cloudfront\.net|amazoncognito\.com)(\.cn)?\b/g, "(address)"],
  [/(?<!\d)\d{12}(?!\d)/g, "(account)"],
  [/\b(vpc|subnet|sg|sgr|rtb|eni|vpce|rtbassoc|cluster|db)-[0-9A-Za-z]{8,}\b/g, "(id)"],
  [/\b[ZE](?=[A-Z]*\d)[A-Z0-9]{9,31}\b/g, "(id)"],
  [/\b(AKIA|ASIA|AROA|AIDA)[A-Z0-9]{12,}\b/g, "(id)"],
  [/[^\s@"'<>(]+@[^\s@"'<>)]+\.[a-zA-Z]{2,}/g, "(email)"],
];
export function hide(text, given = []) {
  // The longest first, so that a part of a value never leaves the rest standing.
  const secrets = given.filter((v) => typeof v === "string" && v.length > 3 && !/^v?\d+(\.\d+)+$/.test(v)).toSorted((a, b) => b.length - a.length);
  const without = secrets.reduce((all, v) => all.replaceAll(v, "(hidden)"), String(text));
  return OF_THE_ACCOUNT.reduce((all, [what, word]) => all.replace(what, word), without);
}
/** On GitHub everything goes through `hide`. On your own machine you see it as it is. */
export const sayer = (given, env = process.env) => (print) => (text) => print(env.GITHUB_ACTIONS ? hide(text, given) : text);

export const version = (url) => fetch(url, { signal: AbortSignal.timeout(20_000) }).then((r) => r.json()).then((h) => h.version).catch(() => undefined);
/** Whether an address answers with this version within five minutes. */
export async function answers(io, host, wanted) {
  for (let tries = 0; tries < 20; tries++) {
    if (await io.version(`https://${host}/v1/health`) === wanted) return true;
    await io.wait(15);
  }
  return false;
}
