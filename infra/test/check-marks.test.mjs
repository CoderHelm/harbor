import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createServer } from "node:http";
import test from "node:test";
import { fileURLToPath } from "node:url";

const program = fileURLToPath(new URL("../check-marks.mjs", import.meta.url));

/** Runs the check against a store that shows what was written only after a while. */
async function against(late, broken = false) {
  const kept = new Map();
  const shown = (key) => kept.has(key) && Date.now() - kept.get(key) >= late;
  const server = createServer((ask, answer) => {
    const url = new URL(ask.url, "http://localhost");
    const key = url.pathname.slice(1);
    if (broken) return answer.writeHead(403).end();
    if (ask.method === "PUT") {
      kept.set(key, Date.now());
      return answer.end();
    }
    const prefix = url.searchParams.get("prefix");
    if (prefix) return answer.end([...kept.keys()].filter((k) => k.startsWith(prefix) && shown(k)).map((k) => `<Key>${k}</Key>`).join(""));
    return answer.writeHead(shown(key) ? 200 : 404).end();
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const args = [program, "--bucket", "b", "--region", "us-east-1", "--pairs", "60", "--at-once", "20", "--endpoint", `http://127.0.0.1:${server.address().port}`];
  const env = { ...process.env, AWS_ACCESS_KEY_ID: "id", AWS_SECRET_ACCESS_KEY: "secret" };
  const said = await new Promise((done) => execFile(process.execPath, args, { env }, (error, out) => done({ code: error?.code ?? 0, out })));
  server.close();
  return said;
}

test("in a store that gives the latest write nobody is missed", async () => {
  const { code, out } = await against(0);
  assert.equal(code, 0, out);
  assert.match(out, / 0 {2}both missed each other/);
});

test("a store that is late is found out", async () => {
  const { code, out } = await against(500);
  assert.equal(code, 1);
  assert.match(out, /does not hold/);
});

test("a pair that could not be tried proves nothing", async () => {
  const { code, out } = await against(0, true);
  assert.equal(code, 1);
  assert.match(out, /proves nothing/);
});
