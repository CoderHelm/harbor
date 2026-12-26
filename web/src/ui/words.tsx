import { Fragment } from "react";

/** Long, in one piece, and with a place inside where it can be parted. */
const long = /\S{16,}/g;
const joints = /[/.@_?&=-]/;

/** The parts of an address or a reference. Each ends after one of its marks, and none is a letter or two alone. */
function parts(word: string) {
  const out: string[] = [];
  for (const piece of word.match(/[^/.@_?&=-]+[/.@_?&=-]*|[/.@_?&=-]+/g) ?? [word]) {
    const last = out.at(-1);
    if (last !== undefined && (last.length < 4 || piece.length < 4)) out[out.length - 1] = last + piece;
    else out.push(piece);
  }
  return out;
}

/** A text with addresses or references in it. One that is too long for its line goes on after / . @ or -, and not in the middle of a word. */
export function Addresses({ text }: { text: string }) {
  if (!text.match(long)?.some((w) => joints.test(w))) return text;
  return text.split(/(\S{16,})/).map((word, n) => (n % 2 ? parts(word).map((part, i) => <Fragment key={`${n}-${i}`}>{i > 0 && <wbr />}{part}</Fragment>) : word));
}
/** The same for what may be a text or anything else. */
export const parted = <T,>(words: T) => (typeof words === "string" ? <Addresses text={words} /> : words);
