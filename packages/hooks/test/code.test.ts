import assert from "node:assert/strict";
import { test } from "node:test";
import { readBarcodes } from "zxing-wasm/reader";
import { type Drawing, base32, drawBars, drawQr, entryCode } from "../src/code.ts";
import { dayIn, directionOf, localeFor, writer } from "../src/format.ts";

/** Reads base32 back, with code that shares nothing with what wrote it. */
function read(text: string): Uint8Array<ArrayBuffer> {
  const bits = [...text].map((c) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c).toString(2).padStart(5, "0")).join("");
  return Uint8Array.from(bits.match(/.{8}/g) ?? [], (b) => Number.parseInt(b, 2));
}

test("base32 writes what the standard's examples say", () => {
  for (const [plain, coded] of [["", ""], ["f", "MY"], ["fo", "MZXQ"], ["foo", "MZXW6"], ["foob", "MZXW6YQ"], ["fooba", "MZXW6YTB"], ["foobar", "MZXW6YTBOI"]] as const) {
    assert.equal(base32(new TextEncoder().encode(plain)), coded);
  }
});

test("an entry code holds the pass, the time and a signature that a door can check", async () => {
  const kind = { name: "ECDSA", namedCurve: "P-256" };
  const pair = await crypto.subtle.generateKey(kind, false, ["sign", "verify"]);
  const sign = async (of: Uint8Array<ArrayBuffer>) => new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, pair.privateKey, of));
  const pass = "0193f1c2-7a5e-7c31-9d42-0b1e2f3a4b5c";
  const at = Date.UTC(2030, 0, 7, 11, 30, 5, 700);
  const text = await entryCode({ sign }, pass, at);
  // Only capitals and digits, which make the smallest picture.
  assert.match(text, /^HB2[A-Z2-7]{135}$/);
  const bytes = read(text.slice(3));
  assert.equal(Buffer.from(bytes.slice(0, 16)).toString("hex"), pass.replaceAll("-", ""));
  assert.equal(new DataView(bytes.buffer).getUint32(16), Math.floor(at / 1000));
  const signed = Buffer.concat([Buffer.from("harbor entry code 2"), bytes.slice(0, 20)]);
  const good = (of: Uint8Array) => crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, pair.publicKey, bytes.slice(20, 84), new Uint8Array(of));
  assert.equal(await good(signed), true);
  signed[20] = (signed[20] as number) ^ 1;
  assert.equal(await good(signed), false);
  // 41 cells and the empty edge of 4 that a scanner asks for.
  assert.equal(drawQr(text).wide, 49);
});

/** The drawing as a grey picture, `scale` dots to a cell. */
function photo(d: Drawing, scale: number, light = 255, dark = 0): ImageData {
  const high = d.high === 1 ? 60 : d.high * scale;
  const width = d.wide * scale;
  const data = new Uint8ClampedArray(width * high * 4).fill(light);
  for (const [x, y, w] of d.cells) {
    for (let row = d.high === 1 ? 0 : y * scale; row < (d.high === 1 ? high : (y + 1) * scale); row++) data.fill(dark, (row * width + x * scale) * 4, (row * width + (x + w) * scale) * 4);
  }
  for (let n = 3; n < data.length; n += 4) data[n] = 255;
  return { data, width, height: high, colorSpace: "srgb" } as ImageData;
}

/** The picture out of focus: every dot becomes the mean of those around it. */
function blur(of: ImageData, by: number): ImageData {
  const { width, height } = of;
  let from = of.data;
  for (const step of [1, width]) {
    const to = new Uint8ClampedArray(from);
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const [at, end] = step === 1 ? [x, width] : [y, height];
        let [sum, n] = [0, 0];
        for (let k = Math.max(0, at - by); k <= Math.min(end - 1, at + by); k++, n++) sum += from[(y * width + x + (k - at) * step) * 4] as number;
        to.fill(sum / n, (y * width + x) * 4, (y * width + x) * 4 + 3);
      }
    }
    from = to;
  }
  return { data: from, width, height, colorSpace: "srgb" } as ImageData;
}

const LONG = `HB2${"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".repeat(5).slice(0, 135)}`;
const scan = async (of: ImageData) => (await readBarcodes(of, { formats: ["QRCode", "Code128"] })).map((r) => [r.format, r.text]);

test("a reader that is not ours reads both kinds of code", async () => {
  assert.deepEqual(await scan(photo(drawQr(LONG), 4)), [["QRCode", LONG]]);
  for (const text of ["PJJ123C", "0012345678905", "TW-0042 a~", "0004217", "12", "123", "1234", "A1234", "A12345", "A123456B", "A1234567B", "9".repeat(20)]) assert.deepEqual(await scan(photo(drawBars(text) as Drawing, 2)), [["Code128", text]]);
  // Two digits are one sign: the bars of a number are wider than those of as many letters.
  assert.deepEqual(["0004217", "00042170", "ABCDEFG"].map((text) => drawBars(text)?.wide), [110, 99, 132]);
  // Every sign of the set at least once.
  const signs = Array.from({ length: 95 }, (_, n) => String.fromCharCode(32 + n)).join("");
  for (let n = 0; n < 95; n += 19) assert.deepEqual(await scan(photo(drawBars(`x${signs.slice(n, n + 19)}x`) as Drawing, 2)), [["Code128", `x${signs.slice(n, n + 19)}x`]]);
  assert.equal(drawBars("né"), null);
});

test("an entry code is still read from a dim phone and out of focus", async () => {
  const drawn = drawQr(LONG);
  for (const [light, dark] of [[255, 0], [120, 0], [60, 0], [255, 150]] as const) assert.deepEqual(await scan(photo(drawn, 4, light, dark)), [["QRCode", LONG]], `${light} on ${dark}`);
  assert.deepEqual(await scan(blur(photo(drawn, 6), 2)), [["QRCode", LONG]]);
  const bars = drawBars("0004217") as Drawing;
  for (const [light, dark] of [[255, 0], [120, 0], [60, 0], [255, 150]] as const) assert.deepEqual(await scan(photo(bars, 3, light, dark)), [["Code128", "0004217"]], `bars, ${light} on ${dark}`);
  assert.deepEqual(await scan(blur(photo(drawn, 6, 90, 10), 2)), [["QRCode", LONG]]);
});

test("a language without a country is written as in the club's", () => {
  assert.deepEqual([localeFor(undefined, undefined), localeFor(undefined, "GB"), localeFor("en", "US"), localeFor("en-US", "GB"), localeFor("zh-Hant", "TW")], ["en-US", "en-GB", "en-US", "en-US", "zh-Hant-TW"]);
  const late = "2030-01-08T04:30:00Z";
  assert.deepEqual([dayIn("America/New_York", Date.parse(late)), dayIn("Europe/Berlin", Date.parse(late))], ["2030-01-07", "2030-01-08"]);
  assert.equal(writer("en-US", false).time("2030-01-07T05:00:00Z", "America/New_York"), "00:00");
});

test("dates, lists and the way to read follow the language", () => {
  assert.deepEqual(["en-US", "ar-EG", "he", "ur-PK", "de"].map(directionOf), ["ltr", "rtl", "rtl", "rtl", "ltr"]);
  const write = writer("en-US");
  const now = Date.now();
  assert.deepEqual([write.weekdayShort("2030-01-07"), writer("de").weekdayShort("2030-01-07"), writer("ar-EG").weekdayShort("2030-01-07")], ["Mon", "Mo", "ن"]);
  const six = "2030-01-07T11:00:00Z";
  assert.deepEqual([write, writer("en-US", false), writer("de")].map((w) => w.time(six, "America/New_York").replace(/\s/g, " ")), ["6:00 AM", "06:00", "06:00"]);
  assert.match(write.moment(now, now), /^\d+:\d\d/);
  assert.match(write.moment(now - 3 * 86_400_000, now), /^[A-Z][a-z]+ \d+/);
});
