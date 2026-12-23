// The guide has every component, option and element there is, and its code compiles.
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import ts from "typescript";

process.chdir(new URL(".", import.meta.url).pathname);
const page = (name) => readFileSync(`../docs/developers/${name}.md`, "utf8");
const problems = [];
const need = (text, what, where) => text.includes(what) || problems.push(`${where} does not mention ${what}`);

/** The components of a package, each with the names of its options. */
function componentsOf(entry) {
  const program = ts.createProgram([entry], { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.ESNext, moduleResolution: ts.ModuleResolutionKind.Bundler, allowImportingTsExtensions: true, noEmit: true, strict: true, skipLibCheck: true });
  const checker = program.getTypeChecker();
  const source = program.getSourceFile(entry);
  return checker.getExportsOfModule(checker.getSymbolAtLocation(source)).flatMap((one) => {
    const [call] = /^[A-Z]/.test(one.name) ? checker.getTypeOfSymbolAtLocation(one, source).getCallSignatures() : [];
    if (!call) return [];
    const [props] = call.getParameters();
    return [{ name: one.name, options: props ? checker.getTypeOfSymbolAtLocation(props, source).getProperties().map((p) => p.name) : [] }];
  });
}

const [elements, native, hooks] = [page("elements"), page("react-native"), page("hooks")];
const web = componentsOf("react/src/index.ts");
const phone = componentsOf("react-native/src/index.ts");
if (web.length < 10 || phone.length < 10) problems.push("the components could not be read from the types");
const same = new Set(web.flatMap((c) => c.options));
for (const { name, options } of web) {
  need(elements, name === "HarborProvider" ? "## HarborProvider" : `<${name} `, "elements.md");
  for (const option of options) if (option !== "children") need(elements, ["item", "timeZone", "planId"].includes(option) ? `${option}=` : `\`${option}\``, `elements.md, about ${name},`);
}
for (const { name, options } of phone) {
  need(native, name === "HarborProvider" ? name : `\`${name}\``, "react-native.md");
  for (const option of options) if (!same.has(option)) need(native, `\`${option}\``, `react-native.md, about ${name},`);
}
for (const { name } of web) if (!phone.some((c) => c.name === name)) problems.push(`React Native has no ${name}`);
for (const [, name] of readFileSync("react/src/elements.tsx", "utf8").matchAll(/^  "(harbor-[a-z-]+)":/gm)) need(elements, `<${name}`, "elements.md");
for (const [name] of readFileSync("hooks/src/index.ts", "utf8").matchAll(/\buse(?!Inside|Carried|IsChecked|Online)[A-Z]\w+/g)) if (!/^use(Request)$/.test(name)) need(hooks, `\`${name}(`, "hooks.md");

// Code that begins with an import is whole, so it has to compile as it stands.
rmSync(".docs", { recursive: true, force: true });
mkdirSync(".docs");
let blocks = 0;
for (const name of readdirSync("../docs/developers").filter((f) => f.endsWith(".md")).map((f) => f.slice(0, -3))) {
  for (const [, kind, code] of page(name).matchAll(/^```(tsx?)[^\n]*\n(import [\s\S]*?)^```/gm)) writeFileSync(`.docs/${name}-${++blocks}.${kind}`, `${code}\nexport {};\n`);
}
writeFileSync(".docs/css.d.ts", 'declare module "*.css";\n');
const paths = Object.fromEntries(["client", "hooks", "react", "react-native"].map((n) => [`@harborforclubs/${n}`, [`../${n}/src/index.ts`]]));
paths["@harborforclubs/client/webhooks"] = ["../client/src/webhooks.ts"];
paths["@harborforclubs/hooks/words/*"] = ["../hooks/src/words/*.ts"];
writeFileSync(".docs/tsconfig.json", JSON.stringify({ compilerOptions: { jsx: "react-jsx", module: "esnext", target: "es2022", moduleResolution: "bundler", lib: ["es2022", "dom", "dom.iterable"], strict: true, noEmit: true, skipLibCheck: true, allowImportingTsExtensions: true, types: ["node"], paths }, include: ["*.ts", "*.tsx"] }));
try {
  execFileSync(process.execPath, [createRequire(import.meta.url).resolve("typescript/bin/tsc"), "-p", ".docs"], { encoding: "utf8" });
  rmSync(".docs", { recursive: true });
} catch (e) {
  problems.push(String(e.stdout));
}
console.log(problems.length ? problems.join("\n") : `${web.length} components, ${phone.length} for phones and ${blocks} pieces of code are as the guide says.`);
process.exit(problems.length ? 1 : 0);
