# Webhooks

Harbor can tell your server when something changes. Add the address in Harbor, choose the events, and keep the secret it shows once. It begins with `hbs_`.

An event says what changed and its id, never the details. Read those from the API.

## Check every message

```ts
import { verifyWebhook } from "@harborforclubs/client/webhooks";

const secret = process.env.HARBOR_WEBHOOK_SECRET!;

export async function POST(request: Request): Promise<Response> {
  let event: unknown;
  try {
    event = await verifyWebhook({ body: await request.text(), signature: request.headers.get("Harbor-Signature"), secret });
  } catch {
    return new Response(null, { status: 400 });
  }
  console.log("Put this in your queue", event);
  return new Response(null, { status: 204 });
}
```

This is a route of Next.js, and of every server that takes a `Request`. In Express use `express.raw({ type: "application/json" })` for this route and give it `req.body.toString("utf8")`.

Give it the body exactly as it came, before anything reads it as JSON. It refuses a wrong signature and a message older than five minutes.

In another language: `Harbor-Signature` is `t=1900000000,v1=5f3c...`. Compute HMAC-SHA256 over `t`, a dot and the body, with the whole secret as the key, and compare its hex with `v1` in constant time. While a secret is being changed there are two `v1`, and one of them has to fit.

## Rules to live by

- Answer within ten seconds with a 2xx, and do the work afterwards.
- The same event can come twice. `Harbor-Id` is the same both times, so keep the ones you have done.
- Events can come out of order. Ask the API how things are now.
