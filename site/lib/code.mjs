/** A block of code with its colors. Just enough to tell a comment from a command, and a name from a value. */
import { esc } from "./html.mjs";

const WORDS = {
  js: "async|await|break|case|catch|class|const|default|do|else|export|extends|finally|for|from|function|if|import|in|let|new|of|return|switch|throw|try|type|typeof|while",
  python: "and|as|def|del|elif|else|except|for|from|if|import|in|is|lambda|not|or|raise|return|try|while|with",
  rust: "as|async|await|const|else|enum|fn|for|if|impl|in|let|loop|match|mod|mut|pub|return|self|struct|type|use|where|while",
  sql: "AND|AS|BY|COMMIT|CREATE|DELETE|FROM|GROUP|INSERT|INTO|JOIN|LIMIT|NOT|ON|OR|ORDER|SELECT|SET|TABLE|UPDATE|VALUES|WHERE",
};
for (const l of ["ts", "jsx", "tsx", "javascript", "typescript"]) WORDS[l] = WORDS.js;
const HASH = "(?<=^|\\s)#[^\\n]*", NEVER = "(?!)";
const COMMENT = { sh: HASH, bash: HASH, yaml: HASH, python: "#[^\\n]*", sql: "--[^\\n]*", html: "<!--[\\s\\S]*?-->" };
/** Text ends with its line. Only a shell has some that goes on, such as a body between single quotes. */
const TEXT = `"(?:[^"\\\\\\n]|\\\\.)*"|'(?:[^'\\\\\\n]|\\\\.)*'|\`(?:[^\`\\\\]|\\\\.)*\``;

/** c: comment, s: text, k: word of the language or option, n: number or fixed value, p: name of a field, f: command or function. */
function paint(code, lang) {
  const shell = lang === "sh" || lang === "bash", words = WORDS[lang];
  if (!COMMENT[lang] && !words && lang !== "json") return esc(code);
  const rule = new RegExp([
    `(?<c>${COMMENT[lang] ?? (words ? "\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?\\*\\/" : NEVER)})`, `(?<s>${shell ? `${TEXT}|'[^']*'` : TEXT})`,
    `(?<k>${words ? `\\b(?:${words})\\b` : shell ? "(?<=\\s)--?[a-zA-Z][\\w-]*" : NEVER})`,
    `(?<n>${shell ? "\\$\\{?\\w+\\}?" : lang === "html" || lang === "yaml" ? NEVER : "\\b(?:true|false|null|undefined|True|False|None)\\b|(?<![\\w.])-?\\d[\\d_.]*\\b"})`,
    `(?<f>${shell ? "(?<=^|\\n|\\| |&& )(?!export\\b)[a-z][\\w./-]*(?=\\s|$)" : words && lang !== "sql" ? "\\b[A-Za-z_]\\w*(?=\\()" : NEVER})`,
  ].join("|"), "g");
  let out = "", at = 0;
  for (const m of code.matchAll(rule)) {
    const [kind] = Object.entries(m.groups).find(([, v]) => v !== undefined), name = kind === "s" && lang === "json" && /^\s*:/.test(code.slice(m.index + m[0].length));
    out += `${esc(code.slice(at, m.index))}<span class="${name ? "p" : kind}">${esc(m[0])}</span>`;
    at = m.index + m[0].length;
  }
  return out + esc(code.slice(at));
}

/** `title="file.ts"` after the language names a block. */
export const said = (info, key) => info.match(new RegExp(`${key}="([^"]+)"`))?.[1];
export const codeBlock = (code, info = "") => {
  const lang = info.split(/[\s{]/)[0], title = said(info, "title");
  return `<div class="code" data-copy>${title ? `<p class="named">${esc(title)}</p>` : ""}<pre tabindex="0"><code>${paint(code.trimEnd(), lang)}</code></pre></div>`;
};
