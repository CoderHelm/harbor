/** What a page of this site may load, read from the template so that a page is tried under the same rule it is served with. */
import { readFileSync } from "node:fs";
export const TEMPLATE = readFileSync(new URL("template.yaml", import.meta.url), "utf8");
export const CSP = TEMPLATE.match(/ContentSecurityPolicy: "([^"]+)"/)[1].replace("; upgrade-insecure-requests", "");
