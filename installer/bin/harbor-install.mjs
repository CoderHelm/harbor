#!/usr/bin/env node
import { createInterface } from "node:readline/promises";
import { aws, awsInTerminal } from "../lib/aws.mjs";
import { main } from "../lib/commands.mjs";
import { fetchRelease } from "../lib/release.mjs";

const lines = createInterface({ input: process.stdin, output: process.stdout });
const ask = async (question, usual = "") => (await lines.question(`${question}${usual ? ` [${usual}]` : ""}: `)).trim() || usual;
const wait = (seconds) => new Promise((done) => setTimeout(done, seconds * 1000));

main(process.argv.slice(2), { aws, awsInTerminal, ask, wait, fetchRelease, say: console.log, env: process.env })
  .then((code) => { process.exitCode = code; })
  .catch((error) => { console.error(`\n${error.message}`); process.exitCode = 1; })
  .finally(() => lines.close());
