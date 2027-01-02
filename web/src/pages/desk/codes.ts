import BarcodeFormat from "@zxing/library/esm/core/BarcodeFormat";
import BinaryBitmap from "@zxing/library/esm/core/BinaryBitmap";
import HybridBinarizer from "@zxing/library/esm/core/common/HybridBinarizer";
import DecodeHintType from "@zxing/library/esm/core/DecodeHintType";
import Code128Reader from "@zxing/library/esm/core/oned/Code128Reader";
import Code39Reader from "@zxing/library/esm/core/oned/Code39Reader";
import MultiFormatUPCEANReader from "@zxing/library/esm/core/oned/MultiFormatUPCEANReader";
import QRCodeReader from "@zxing/library/esm/core/qrcode/QRCodeReader";
import RGBLuminanceSource from "@zxing/library/esm/core/RGBLuminanceSource";

const hints = new Map<DecodeHintType, unknown>([
  [DecodeHintType.TRY_HARDER, true],
  [DecodeHintType.POSSIBLE_FORMATS, [BarcodeFormat.EAN_13, BarcodeFormat.EAN_8, BarcodeFormat.UPC_A]],
]);
const square = new QRCodeReader(), bars = [new Code128Reader(), new MultiFormatUPCEANReader(hints), new Code39Reader()];

/** The angles a picture is looked at from, one after the other. At each of them the reader misses some square codes that it reads at another, however clear the picture is. */
export const ANGLES = [0, 20, 90, 30, -12];

/** What is light and what is dark in the picture, turned about its middle. One that stands askew is drawn smaller, so that its corners stay in it. What was outside has the light of the nearest edge. */
function turned(light: Uint8ClampedArray, width: number, height: number, angle: number) {
  const askew = angle % 90 !== 0, [w, h] = askew ? [Math.round(width * 8 / 9), Math.round(height * 8 / 9)] : [width, height], step = askew ? 1.35 : 1;
  const out = new Uint8ClampedArray(w * h), across = Math.cos(angle * Math.PI / 180) * step, down = Math.sin(angle * Math.PI / 180) * step;
  for (let y = 0, i = 0; y < h; y++) {
    const [left, top] = [-(w - 1) / 2, y - (h - 1) / 2];
    let [u, v] = [(width - 1) / 2 + across * left + down * top, (height - 1) / 2 - down * left + across * top];
    for (let x = 0; x < w; x++, i++, u += across, v -= down) out[i] = light[Math.min(height - 1, Math.max(0, Math.round(v))) * width + Math.min(width - 1, Math.max(0, Math.round(u)))]!;
  }
  return new BinaryBitmap(new HybridBinarizer(new RGBLuminanceSource(out, w, h)));
}

function read(picture: BinaryBitmap, readers: (typeof square | (typeof bars)[number])[]) {
  for (const reader of readers) {
    // A reader that finds nothing throws.
    try {
      const text = reader.decode(picture, hints as never).getText().trim();
      if (text) return text;
    } catch { /* The next one looks. */ }
  }
  return undefined;
}

/** The code in a picture, if there is one, looked at from this angle. `sure` says that the code proves by itself that it was read whole. */
export function codeIn({ data, width, height }: Pick<ImageData, "data" | "width" | "height">, angle = 0): { text: string; sure: boolean } | undefined {
  const light = new Uint8ClampedArray(width * height);
  for (let i = 0; i < light.length; i++) light[i] = (data[i * 4]! + 2 * data[i * 4 + 1]! + data[i * 4 + 2]!) / 4;
  const picture = turned(light, width, height, angle), whole = read(picture, [square]);
  if (whole) return { text: whole, sure: true };
  // Bars are read from left to right, so a picture that stands askew is only for the square codes.
  const lines = angle % 90 ? undefined : read(picture, bars);
  if (!lines) return undefined;
  // The edge of a square code can pass for a few bars.
  for (const at of ANGLES.filter((a) => a % 90)) {
    const text = read(turned(light, width, height, at), [square]);
    if (text) return { text, sure: true };
  }
  return { text: lines, sure: false };
}
