import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";

/** An OpenID provider for the tests. Whoever is set as `person` is signed in without a question. */
export async function provider(client: string, secret: string) {
  const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const keys = { keys: [{ ...publicKey.export({ format: "jwk" }), kid: "k", use: "sig", alg: "ES256" }] };
  const codes = new Map<string, Record<string, string>>();
  const now = { person: { sub: "u-1", email: "grace.lin@tidewater.example.com", email_verified: true, name: "Grace Lin", groups: ["desk"], amr: ["pwd", "mfa"] } as Record<string, unknown> };
  const b64 = (v: unknown) => Buffer.from(JSON.stringify(v)).toString("base64url");
  let issuer = "";
  const server = createServer(async (request, response) => {
    const url = new URL(request.url ?? "/", issuer);
    const json = (status: number, body: unknown) => response.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
    if (url.pathname === "/.well-known/openid-configuration") return json(200, {
      issuer, authorization_endpoint: `${issuer}/authorize`, token_endpoint: `${issuer}/token`, jwks_uri: `${issuer}/keys`, response_types_supported: ["code"], scopes_supported: ["openid", "email", "profile", "offline_access"],
      id_token_signing_alg_values_supported: ["ES256"], token_endpoint_auth_methods_supported: ["client_secret_basic", "client_secret_post"], code_challenge_methods_supported: ["S256"],
    });
    if (url.pathname === "/keys") return json(200, keys);
    if (url.pathname === "/authorize") {
      const asked = Object.fromEntries(url.searchParams);
      const code = randomBytes(16).toString("hex");
      codes.set(code, asked);
      return response.writeHead(302, { location: `${asked.redirect_uri}?${new URLSearchParams({ code, state: asked.state! })}` }).end();
    }
    if (url.pathname === "/token") {
      let body = "";
      for await (const part of request) body += part;
      const form = new URLSearchParams(body);
      const basic = Buffer.from((request.headers.authorization ?? "").replace("Basic ", ""), "base64").toString().split(":").map(decodeURIComponent);
      if ((form.get("client_secret") ?? basic[1]) !== secret) return json(401, { error: "invalid_client" });
      const asked = codes.get(form.get("code") ?? "");
      if (form.get("grant_type") === "authorization_code") {
        codes.delete(form.get("code") ?? "");
        if (!asked || createHash("sha256").update(form.get("code_verifier") ?? "").digest("base64url") !== asked.code_challenge) return json(400, { error: "invalid_grant" });
      }
      const at = Math.floor(Date.now() / 1000);
      const claims = { iss: issuer, aud: client, iat: at, exp: at + 300, auth_time: at, ...(asked ? { nonce: asked.nonce } : {}), ...now.person };
      const text = `${b64({ alg: "ES256", kid: "k", typ: "JWT" })}.${b64(claims)}`;
      const id_token = `${text}.${sign("sha256", Buffer.from(text), { key: privateKey, dsaEncoding: "ieee-p1363" }).toString("base64url")}`;
      return json(200, { access_token: "a", token_type: "Bearer", expires_in: 300, id_token, refresh_token: "r" });
    }
    json(404, {});
  });
  await new Promise<void>((ready) => { server.listen(0, "127.0.0.1", ready); });
  issuer = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  return { issuer, now, close: () => server.close() };
}
