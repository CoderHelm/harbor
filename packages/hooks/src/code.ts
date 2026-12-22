import type { Harbor } from "@harborforclubs/client";
import { encode } from "uqr";

/** The P-256 key a sign-in is tied to. It never leaves the browser or the phone, which signs with it. */
export type Signer = { sign(bytes: Uint8Array<ArrayBuffer>): Promise<Uint8Array> };

/** The key of whoever is signed in. Null when there is none, or when the sign-in is tied to no key. */
export async function signerOf(harbor: Harbor): Promise<Signer | null> {
  return (await (harbor.signIn as { device?: () => Promise<Signer | null> }).device?.()) ?? null;
}

const LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

export function base32(bytes: Uint8Array): string {
  let [out, held, bits] = ["", 0, 0];
  for (const b of bytes) {
    held = ((held << 8) | b) & 0xfff;
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      out += LETTERS[(held >> bits) & 31];
    }
  }
  return bits ? out + LETTERS[(held << (5 - bits)) & 31] : out;
}

/**
 * An entry code: `HB2`, then in base32 the id of the pass, the time in seconds and a signature over both.
 * It holds no name, and a door takes it only once and only for a short while.
 */
export async function entryCode(signer: Signer, passId: string, at: number): Promise<string> {
  const body = new Uint8Array(20);
  passId.replace(/-/g, "").match(/../g)?.forEach((pair, n) => (body[n] = Number.parseInt(pair, 16)));
  new DataView(body.buffer).setUint32(16, Math.floor(at / 1000));
  const before = new TextEncoder().encode("harbor entry code 2");
  const signature = await signer.sign(join(before, body));
  return `HB2${base32(join(body, signature))}`;
}

function join(a: Uint8Array, b: Uint8Array): Uint8Array<ArrayBuffer> {
  const all = new Uint8Array(a.length + b.length);
  all.set(a);
  all.set(b, a.length);
  return all;
}

/** A code as dark cells. `wide` and `high` hold the empty edge a scanner needs. A bar code has one row. */
export type Drawing = { wide: number; high: number; cells: [x: number, y: number, width: number][] };

/** Cells next to each other become one, so there are no hairlines between them. */
function runs(row: boolean[], y: number, edge: number): Drawing["cells"] {
  const out: Drawing["cells"] = [];
  row.forEach((dark, x) => {
    if (!dark) return;
    if (row[x - 1]) (out[out.length - 1] as [number, number, number])[2]++;
    else out.push([x + edge, y + edge, 1]);
  });
  return out;
}

export function drawQr(text: string): Drawing {
  const { data } = encode(text, { ecc: "M", border: 0 });
  return { wide: data.length + 8, high: data.length + 8, cells: data.flatMap((row, y) => runs(row, y, 4)) };
}

// The widths of the bars and gaps of each sign of Code 128, in its own order.
const BARS =
  "212222222122222221121223121322131222122213122312132212221213221312231212112232122132122231113222123122123221223211221132221231213212223112312131311222321122321221312212322112322211212123212321232121111323131123131321112313132113132311211313231113231311112133112331132131113123113321133121313121211331231131213113213311213131311123311321331121312113312311332111314111221411431111111224111422121124121421141122141221112214112412122114122411142112142211241211221114413111241112134111111242121142121241114212124112124211411212421112421211212141214121412121111143111341131141114113114311411113411311113141114131311141411131211412211214211232";
const [START_B, START_C, TO_B, TO_C] = [104, 105, 100, 99];
const STOP = "2331112";

/** A text as the signs of Code 128. Set C writes two digits as one sign, so a number gets half the bars and each is wider. */
function signsOf(text: string): number[] {
  const out: number[] = [];
  let set = 0;
  for (let n = 0; n < text.length; ) {
    const digits = /^\d*/.exec(text.slice(n))?.[0].length ?? 0;
    // Changing over takes a sign of its own, so in the middle it pays only for a longer number.
    const pairs = set === START_C ? digits >= 2 : digits >= (n === 0 || n + digits === text.length ? 4 : 6);
    const wanted = pairs && (set === START_C || digits % 2 === 0 || n === 0) ? START_C : START_B;
    if (wanted !== set) out.push(set === 0 ? wanted : wanted === START_C ? TO_C : TO_B);
    set = wanted;
    out.push(set === START_C ? Number(text.slice(n, n + 2)) : text.charCodeAt(n) - 32);
    n += set === START_C ? 2 : 1;
  }
  return out;
}

/** Code 128, which has every sign on a keyboard. Null for a text it cannot write. */
export function drawBars(text: string): Drawing | null {
  if (!/^[ -~]+$/.test(text)) return null;
  const signs = signsOf(text);
  const check = signs.reduce((sum, s, n) => sum + s * Math.max(n, 1), 0) % 103;
  const widths = [...signs, check].map((s) => BARS.slice(s * 6, s * 6 + 6)).join("") + STOP;
  const row = [...widths].flatMap((w, n) => Array<boolean>(Number(w)).fill(n % 2 === 0));
  return { wide: row.length + 20, high: 1, cells: runs(row, 0, 0).map(([x, y, w]) => [x + 10, y, w]) };
}
