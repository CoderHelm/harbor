// A club that signs its members in by itself, and wants them signed in with Harbor too.
// Run it with Node 22 or newer, and nothing else:
//   node own-sign-in.mjs keys                      makes a key, and prints the public half to paste into Harbor
//   HARBOR=... KEY=hbp_... SECRET=hbc_... node own-sign-in.mjs member-42
import { createPrivateKey, createPublicKey, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";

const FILE = "own-sign-in.key";
const ISSUER = "https://login.example.com";
const { HARBOR = "http://localhost:4601", KEY, SECRET } = process.env;

const [who] = process.argv.slice(2);
if (who === "keys") {
  if (!existsSync(FILE)) {
    const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
    writeFileSync(FILE, privateKey.export({ type: "pkcs8", format: "pem" }), { mode: 0o600 });
  }
  const { kty, crv, x, y } = createPublicKey(readFileSync(FILE)).export({ format: "jwk" });
  console.log(JSON.stringify({ issuer: ISSUER, keys: { keys: [{ kty, crv, x, y, kid: "2026-01" }] } }, null, 2));
  process.exit(0);
}
if (!who || !KEY || !SECRET) throw new Error("Set KEY and SECRET, and say which member of yours it is.");

// Any JWT library can do this. It is written out to show that there is nothing else to it.
const part = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
const now = Math.floor(Date.now() / 1000);
const head = { alg: "ES256", kid: "2026-01", typ: "JWT" };
// Add `auth_time` only with the moment they last typed a password or used a passkey at your place, from what you keep about
// their visit. Harbor lets somebody pay for ten minutes after it, so never put the time of this request there.
const claims = { iss: ISSUER, aud: HARBOR, sub: who, iat: now, exp: now + 120, jti: randomUUID() };
const text = `${part(head)}.${part(claims)}`;
const mark = sign("sha256", Buffer.from(text), { key: createPrivateKey(readFileSync(FILE)), dsaEncoding: "ieee-p1363" });

const response = await fetch(`${HARBOR}/v1/oauth/token`, {
  method: "POST",
  body: new URLSearchParams({
    grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
    subject_token_type: "urn:ietf:params:oauth:token-type:jwt",
    subject_token: `${text}.${mark.toString("base64url")}`,
    client_id: KEY,
    client_secret: SECRET,
  }),
});
const body = await response.json();
// The first time, `error` is `link_needed`: see the guide.
console.log(response.status, response.ok ? { ...body, access_token: "hbm_a_...", refresh_token: "hbm_r_..." } : body);
