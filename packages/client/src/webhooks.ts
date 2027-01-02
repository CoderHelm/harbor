import { HarborError } from "./errors.ts";

export type WebhookCheck = {
  /** The body exactly as it arrived, before anything reads it as JSON. */
  body: string;
  /** The `Harbor-Signature` header. */
  signature: string | null | undefined;
  /** The secret of this webhook. Two while you change from one to the other. */
  secret: string | string[];
  /** How old a message may be, in seconds. Five minutes when left out. */
  tolerance?: number;
  /** The time now, in milliseconds, for tests. */
  now?: number;
};

const bad = (detail: string) => new HarborError({ type: "bad_signature", status: 400, detail });

/**
 * Checks that a webhook came from your Harbor and is not an old one sent again, and gives back what it says.
 * Throws a HarborError when it is not so. Answer 400 then.
 */
export async function verifyWebhook<T = unknown>(check: WebhookCheck): Promise<T> {
  const { body, signature, secret, tolerance = 300, now = Date.now() } = check;
  const parts = (signature ?? "").split(",").map((p) => p.trim().split("=", 2) as [string, string | undefined]);
  const time = parts.find((p) => p[0] === "t")?.[1] ?? "";
  if (!/^\d{1,12}$/.test(time)) throw bad("There is no Harbor-Signature header that can be read.");
  const given = parts.filter((p) => p[0] === "v1" && /^[0-9a-f]{64}$/.test(p[1] ?? "")).map((p) => bytes(p[1] as string));
  const text = new TextEncoder();
  let good = false;
  for (const one of [secret].flat()) {
    if (!one) throw bad("The secret of this webhook is not set.");
    const key = await crypto.subtle.importKey("raw", text.encode(one), { name: "HMAC", hash: "SHA-256" }, false, ["verify"]);
    // The platform compares, in the same time whatever is wrong.
    for (const sign of given) good = (await crypto.subtle.verify("HMAC", key, sign, text.encode(`${time}.${body}`))) || good;
  }
  if (!good) throw bad("The signature does not fit the body.");
  if (Math.abs(now / 1000 - Number(time)) > tolerance) throw bad("The message is too old.");
  return JSON.parse(body) as T;
}

function bytes(hex: string): Uint8Array<ArrayBuffer> {
  return Uint8Array.from(hex.match(/../g) ?? [], (b) => parseInt(b, 16));
}
