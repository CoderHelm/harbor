/** Puts files in dist/assets under a name with a part of their own hash in it, so a browser can keep them for good. */
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, extname, join } from "node:path";
import { esc } from "./html.mjs";

/** The size of a picture, read from its first bytes. */
export function sizeOf(bytes, name) {
  const ext = extname(name).toLowerCase();
  if (ext === ".png") return [bytes.readUInt32BE(16), bytes.readUInt32BE(20)];
  if (ext === ".svg") { const [, w, h] = bytes.toString("utf8").match(/viewBox="[\d.-]+ [\d.-]+ ([\d.]+) ([\d.]+)"/) ?? []; if (w) return [Math.ceil(w), Math.ceil(h)]; }
  if (ext === ".webp") {
    const kind = bytes.toString("latin1", 12, 16);
    if (kind === "VP8X") return [bytes.readUIntLE(24, 3) + 1, bytes.readUIntLE(27, 3) + 1];
    if (kind === "VP8 ") return [bytes.readUInt16LE(26) & 0x3fff, bytes.readUInt16LE(28) & 0x3fff];
    if (kind === "VP8L") { const b = bytes.readUInt32LE(21); return [(b & 0x3fff) + 1, ((b >> 14) & 0x3fff) + 1]; }
  }
  if (ext === ".jpg" || ext === ".jpeg") for (let at = 2; at < bytes.length - 9;) {
    const mark = bytes[at + 1];
    if (mark >= 0xc0 && mark <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(mark)) return [bytes.readUInt16BE(at + 7), bytes.readUInt16BE(at + 5)];
    at += 2 + bytes.readUInt16BE(at + 2);
  }
  throw new Error(`The size of ${name} cannot be read. Use webp, png, jpg or an svg with a viewBox.`);
}

export function store(dist) {
  const names = new Map();
  mkdirSync(join(dist, "assets"), { recursive: true });
  const keep = (name, bytes) => {
    const ext = extname(name), to = `/assets/${basename(name, ext)}.${createHash("sha256").update(bytes).digest("hex").slice(0, 10)}${ext}`;
    writeFileSync(join(dist, to), bytes);
    return to;
  };
  const file = (path) => {
    if (!names.has(path)) { const bytes = readFileSync(path); names.set(path, { url: keep(path, bytes), size: sizeOf(bytes, path) }); }
    return names.get(path);
  };

  /**
   * A picture of the product. `x-light.webp` or `x.webp` finds `x-dark.webp` beside it, and `x-wide-light.webp` finds `x-phone-light.webp`.
   * It is a link to itself, so it opens larger without a script as well.
   */
  const picture = (path, alt) => {
    if (!existsSync(path)) throw new Error(`There is no picture at ${path}`);
    if (!alt.trim()) throw new Error(`${path} needs words that say what it shows`);
    const other = (from, to) => { const p = path.replace(from, to); return p !== path && existsSync(p) ? p : null; };
    const one = (at, cls) => {
      const { url, size: [w, h] } = file(at), small = at.includes("-wide-") && existsSync(at.replace("-wide-", "-phone-")) ? file(at.replace("-wide-", "-phone-")) : null;
      // Taken at twice the size it is shown at.
      const half = (n) => Math.round(n / 2);
      return `<a class="shot${cls}" href="${url}"><picture>${small ? `<source media="(max-width: 640px)" srcset="${small.url}" width="${half(small.size[0])}" height="${half(small.size[1])}">` : ""}<img src="${url}" width="${half(w)}" height="${half(h)}" alt="${esc(alt)}" loading="lazy" decoding="async"></picture></a>`;
    };
    const dark = path.includes("-dark.") ? null : other(/(?:-light)?(\.\w+)$/, "-dark$1");
    return `<figure>${dark ? one(path, " on-light") + one(dark, " on-dark") : one(path, "")}</figure>`;
  };
  return { keep, file, picture };
}
