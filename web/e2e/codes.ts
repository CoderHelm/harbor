import { BarcodeFormat, Code128Reader, Code39Reader, QRCodeWriter } from "@zxing/library";
import { writeFileSync } from "node:fs";

/** What a camera sees: one byte of light for each point, from left to right and from the top down. */
export type Seen = { width: number; height: number; light: number[] };
export type Kind = "qr" | "code128" | "code39" | "ean13";
const [WIDTH, HEIGHT, BACK] = [1280, 720, 190];

type Tables = { CODE_PATTERNS: number[][]; ALPHABET_STRING: string; CHARACTER_ENCODINGS: number[]; ASTERISK_ENCODING: number };
/** Bars and gaps in turn, each as wide as its number. */
const wide = (all: number[]) => all.map((n, i) => (i % 2 ? "0" : "1").repeat(n)).join("");

/** The bars of a code, 1 where it is dark. */
const bars: Record<Exclude<Kind, "qr">, (text: string) => string> = {
  code128: (text) => {
    const { CODE_PATTERNS } = Code128Reader as unknown as Tables, values = [104, ...[...text].map((c) => c.charCodeAt(0) - 32)];
    return [...values, values.reduce((sum, v, i) => sum + v * Math.max(1, i), 0) % 103, 106].map((v) => wide([...CODE_PATTERNS[v]!])).join("");
  },
  code39: (text) => {
    const { ALPHABET_STRING, CHARACTER_ENCODINGS, ASTERISK_ENCODING } = Code39Reader as unknown as Tables;
    const one = (bits: number) => wide(Array.from({ length: 9 }, (_, i) => ((bits >> (8 - i)) & 1 ? 2 : 1)));
    return [ASTERISK_ENCODING, ...[...text].map((c) => CHARACTER_ENCODINGS[ALPHABET_STRING.indexOf(c)]!), ASTERISK_ENCODING].map(one).join("0");
  },
  ean13: (text) => {
    const odd = ["0001101", "0011001", "0010011", "0111101", "0100011", "0110001", "0101111", "0111011", "0110111", "0001011"];
    const right = (d: number) => [...odd[d]!].map((b) => (b === "1" ? "0" : "1")).join(""), even = (d: number) => [...right(d)].reverse().join("");
    const turns = ["LLLLLL", "LLGLGG", "LLGGLG", "LLGGGL", "LGLLGG", "LGGLLG", "LGGGLL", "LGLGLG", "LGLGGL", "LGGLGL"], [first, ...rest] = [...text].map(Number);
    return `101${rest.slice(0, 6).map((d, i) => (turns[first!]![i] === "L" ? odd[d] : even(d))).join("")}01010${rest.slice(6).map(right).join("")}101`;
  },
};

/** One code on white paper, in the middle of the picture. `upright` turns it by a quarter. */
export function seen(kind: Kind, text: string, upright = false): Seen {
  const light = Array<number>(WIDTH * HEIGHT).fill(BACK), side = 560;
  const matrix = kind === "qr" ? new QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, side, side, new Map()) : undefined;
  const row = kind === "qr" ? "" : `${"0".repeat(10)}${bars[kind](text)}${"0".repeat(10)}`, each = Math.max(2, Math.floor(side / (row.length || 1)));
  const [across, down] = matrix ? [side, side] : [row.length * each, 200];
  for (let y = 0; y < down; y++) for (let x = 0; x < across; x++) {
    const dark = matrix ? matrix.get(x, y) : row[Math.floor(x / each)] === "1", [w, h] = upright ? [down - 1 - y, x] : [x, y];
    light[(((HEIGHT - (upright ? across : down)) >> 1) + h) * WIDTH + ((WIDTH - (upright ? down : across)) >> 1) + w] = dark ? 20 : 245;
  }
  return { width: WIDTH, height: HEIGHT, light };
}

/** A film for the camera that Chromium invents. It shows the same picture all the time. */
export function film(file: string, { width, height, light }: Seen) {
  const colors = Buffer.alloc((width * height) / 2, 128), frame = Buffer.concat([Buffer.from("FRAME\n"), Buffer.from(light), colors]);
  writeFileSync(file, Buffer.concat([Buffer.from(`YUV4MPEG2 W${width} H${height} F10:1 Ip A1:1 C420\n`), frame, frame]));
}
