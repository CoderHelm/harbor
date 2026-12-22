/**
 * A P-256 key that stays on the device. Tokens tied to it are of no use anywhere else. It signs only
 * what this package writes, so keep it for nothing but signing in and Harbor's entry codes.
 */
export type DeviceKey = {
  /** The public half: `x` and `y` in base64url. */
  point(): Promise<{ x: string; y: string }>;
  /** ECDSA with SHA-256 over these bytes, as the 64 bytes of r and s. */
  sign(bytes: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>>;
};

export type Crypto = {
  getRandomValues(bytes: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer>;
  /** SHA-256. */
  digest(bytes: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>>;
};

const KIND = { name: "ECDSA", namedCurve: "P-256" };

export const url64 = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
export const bytes = (text: string) => new TextEncoder().encode(text);

export const webCrypto: Crypto = {
  getRandomValues: (into) => crypto.getRandomValues(into),
  digest: async (of) => new Uint8Array(await crypto.subtle.digest("SHA-256", of)),
};

function keys<T>(run: (store: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  return new Promise((done, stop) => {
    const open = indexedDB.open("harbor", 1);
    open.onupgradeneeded = () => void open.result.createObjectStore("keys");
    open.onerror = () => stop(open.error);
    open.onsuccess = () => {
      const work = open.result.transaction("keys", "readwrite");
      const asked = run(work.objectStore("keys"));
      work.oncomplete = () => {
        open.result.close();
        done(asked.result);
      };
      work.onabort = () => {
        open.result.close();
        stop(work.error);
      };
    };
  });
}

/** A key the browser keeps and does not hand out, not even to this page. Null where there is no place for one. */
export async function browserKey(name: string): Promise<DeviceKey | null> {
  if (typeof indexedDB === "undefined" || !globalThis.crypto?.subtle) return null;
  try {
    let pair = await keys<CryptoKeyPair | undefined>((s) => s.get(name));
    if (!pair) {
      const made = await crypto.subtle.generateKey(KIND, false, ["sign", "verify"]);
      // Another tab may have made one in between. Then that one counts.
      await keys((s) => s.add(made, name)).catch(() => {});
      pair = await keys<CryptoKeyPair | undefined>((s) => s.get(name));
    }
    const { privateKey, publicKey } = pair as CryptoKeyPair;
    const { x = "", y = "" } = await crypto.subtle.exportKey("jwk", publicKey);
    return {
      point: () => Promise.resolve({ x, y }),
      sign: async (of) => new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, privateKey, of)),
    };
  } catch {
    return null;
  }
}

/** The RFC 7638 thumbprint, by which Harbor knows a key. */
export async function thumbprint(key: DeviceKey, crypto: Crypto): Promise<string> {
  const { x, y } = await key.point();
  return url64(await crypto.digest(bytes(`{"crv":"P-256","kty":"EC","x":"${x}","y":"${y}"}`)));
}

/** A DPoP proof (RFC 9449), good for one request. */
export async function proof(key: DeviceKey, crypto: Crypto, about: { method: string; url: string; token?: string; nonce?: string | null }): Promise<string> {
  const at = new URL(about.url);
  const head = { typ: "dpop+jwt", alg: "ES256", jwk: { kty: "EC", crv: "P-256", ...(await key.point()) } };
  const claims = {
    jti: url64(crypto.getRandomValues(new Uint8Array(16))),
    htm: about.method,
    htu: at.origin + at.pathname,
    iat: Math.floor(Date.now() / 1000),
    ...(about.token ? { ath: url64(await crypto.digest(bytes(about.token))) } : {}),
    ...(about.nonce ? { nonce: about.nonce } : {}),
  };
  const text = `${url64(bytes(JSON.stringify(head)))}.${url64(bytes(JSON.stringify(claims)))}`;
  return `${text}.${url64(await key.sign(bytes(text)))}`;
}
