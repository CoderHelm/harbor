/** What the site is served with, read from the template: a page is tried here under the same rule, and the live site is held against it. */
import { readFileSync } from "node:fs";
export const TEMPLATE = readFileSync(new URL("template.yaml", import.meta.url), "utf8");
const one = (pattern) => TEMPLATE.match(pattern)?.[1] ?? (() => { throw new Error(`site/infra/template.yaml has nothing like ${pattern}`); })();
const full = one(/ContentSecurityPolicy: "([^"]+)"/);
export const CSP = full.replace("; upgrade-insecure-requests", "");

/** Every header the template adds, as CloudFront sends it. */
export const HEADERS = {
  "Content-Security-Policy": full,
  "X-Content-Type-Options": one(/ContentTypeOptions: \{ Override: (true) \}/) && "nosniff",
  "X-Frame-Options": one(/FrameOption: (\w+)/),
  "Referrer-Policy": one(/ReferrerPolicy: ([a-z-]+) \}/),
  "Strict-Transport-Security": `max-age=${one(/AccessControlMaxAgeSec: (\d+)/)}${/IncludeSubdomains: true/.test(TEMPLATE) ? "; includeSubDomains" : ""}`,
  ...Object.fromEntries([...TEMPLATE.matchAll(/\{ Header: ([\w-]+), Override: true, Value: (?:"([^"]+)"|([^" }]+)) \}/g)].map((m) => [m[1], m[2] ?? m[3]])),
};
