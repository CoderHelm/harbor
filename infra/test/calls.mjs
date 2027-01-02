/** The program as functions that call each other, read from its source. A function is `file name`, such as `sales.rs charge`. */
import { readdirSync, readFileSync } from "node:fs";

const source = new URL("../../crates/harbor-server/src/", import.meta.url);
const module = (file) => file.replace(/\/mod\.rs$|\.rs$/, "").split("/").at(-1);

/** Every function in the files that `of` takes, with its text and, for one that answers a request, how it is asked. */
export function functions(of) {
  const all = {}, named = {}, asked = {};
  for (const file of readdirSync(source, { recursive: true }).map((f) => f.replaceAll("\\", "/")).filter((f) => f.endsWith(".rs") && of(f))) {
    const text = readFileSync(new URL(file, source), "utf8").split(/#\[cfg\(test\)\]\n(?:pub\S* )?mod tests/)[0], starts = [...text.matchAll(/\bfn (\w+)/g)];
    for (const [, how, where, name] of text.matchAll(/\b(get|post|put|patch|delete)\((?:(\w+)::)?(\w+)\)/g)) asked[`${where ?? module(file)}::${name}`] = how;
    starts.forEach((m, i) => {
      const before = text.slice(starts[i - 1]?.index ?? 0, m.index).split("\n}\n").at(-1), one = (all[`${file} ${m[1]}`] ??= { file, body: "" });
      one.body += text.slice(m.index + m[0].length, starts[i + 1]?.index);
      one.asked ??= before.match(/#\[utoipa::path\(\s*(\w+)/)?.[1];
      (named[m[1]] ??= new Set()).add(`${file} ${m[1]}`);
    });
  }
  const uses = {}, brings = (file, from, name) => (uses[file] ??= (readFileSync(new URL(file, source), "utf8").match(/^use [^;]+;/gm) ?? [])).some((u) => new RegExp(`\\b${module(from)}::(\\{[^;]*\\b)?${name}\\b`).test(u));
  for (const [place, one] of Object.entries(all)) {
    one.asked ??= asked[`${module(one.file)}::${place.split(" ")[1]}`];
    one.calls = [...one.body.matchAll(/(?<![.\w])(?:(\w+)::)?(\w+)(?:::<[^>]*>)?\(/g)].flatMap(([, of, name]) => [...(named[name] ?? [])].filter((next) => {
      const { file } = all[next];
      return of && of !== "self" ? of === "super" || of === "crate" || module(file) === of : file === one.file || brings(one.file, file, name);
    }));
  }
  return all;
}

/** Everything that these functions come to, with the way there. */
export function reached(all, from) {
  const way = Object.fromEntries(from.map((place) => [place, place])), todo = [...from];
  for (let place; (place = todo.shift()); ) for (const next of all[place].calls) if (!(next in way)) {
    way[next] = `${way[place]}, ${next}`;
    todo.push(next);
  }
  return way;
}
