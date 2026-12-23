import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

/** Runs deploy.sh with a stand-in for aws that writes down what it is asked, in order. */
function deploy({ there, refused }, ...words) {
  const at = mkdtempSync(join(tmpdir(), "site-"));
  try {
    for (const folder of ["bin", "infra", "dist"]) mkdirSync(join(at, folder));
    cpSync(fileURLToPath(new URL("../infra/deploy.sh", import.meta.url)), join(at, "infra/deploy.sh"));
    writeFileSync(join(at, "dist/index.html"), "Tidewater");
    writeFileSync(join(at, "bin/aws"), `#!/bin/sh
echo "$1 $2" >> "${at}/asked"
case "$1 $2" in
  "cloudformation describe-stacks") [ ${there ? 1 : 0} = 1 ] || [ -f "${at}/made" ] || exit 1; echo x ;;
  "cloudformation deploy") [ ${refused ? 1 : 0} = 0 ] || exit 1; : > "${at}/made" ;;
esac
`);
    chmodSync(join(at, "bin/aws"), 0o755);
    const { status } = spawnSync("bash", [join(at, "infra/deploy.sh"), "--yes", "--built", ...words], { env: { ...process.env, PATH: `${join(at, "bin")}${delimiter}${process.env.PATH}` } });
    const asked = readFileSync(join(at, "asked"), "utf8").trim().split("\n");
    return { status, order: asked.filter((a) => a === "cloudformation deploy" || a === "cloudfront create-invalidation").map((a) => a.split(" ")[1]) };
  } finally {
    rmSync(at, { recursive: true });
  }
}

test("the pages are up before the stack is changed, also when AWS refuses the change", () => {
  assert.deepEqual(deploy({ there: true }), { status: 0, order: ["create-invalidation", "deploy"] });
  assert.deepEqual(deploy({ there: true, refused: true }), { status: 1, order: ["create-invalidation", "deploy"] });
});

test("the first time the stack is made before there is a place for the pages", () => {
  assert.deepEqual(deploy({ there: false }, "Z1"), { status: 0, order: ["deploy", "create-invalidation"] });
  assert.deepEqual(deploy({ there: false, refused: true }, "Z1"), { status: 1, order: ["deploy"] });
});
