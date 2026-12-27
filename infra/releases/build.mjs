/** Writes template.yaml from infra/lib/releases.mjs. A test fails while the two differ. */
import { writeFileSync } from "node:fs";
import { yaml } from "../lib/deploys.mjs";
import { releases } from "../lib/releases.mjs";

export const written = () => `# Written by infra/releases/build.mjs from infra/lib/releases.mjs. Change that file, not this one.\n${yaml(releases())}`;
export const file = new URL("template.yaml", import.meta.url);
if (process.argv[1]?.endsWith("releases/build.mjs")) writeFileSync(file, written());
