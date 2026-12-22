/** Writes template.yaml from infra/lib/deploys.mjs. A test fails while the two differ. */
import { writeFileSync } from "node:fs";
import { deploys, yaml } from "../lib/deploys.mjs";

export const written = () => `# Written by infra/deploys/build.mjs from infra/lib/deploys.mjs. Change that file, not this one.\n${yaml(deploys())}`;
export const file = new URL("template.yaml", import.meta.url);
if (process.argv[1]?.endsWith("deploys/build.mjs")) writeFileSync(file, written());
