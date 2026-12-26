---
menu: Get events at your own address
description: Hear about changes on your server, and check that a call came from Harbor.
order: 90
also: webhook signature hmac secret event callback push
---

# Webhooks

Harbor can tell your server when something changes. Add the address in Harbor, choose the events, and keep the secret it shows once. It begins with `hbs_`.

An event says what changed and its id, never the details. Read those from the API.

## Check every message

```ts
import { verifyWebhook } from "@harborforclubs/client/webhooks";

app.post("/harbor", express.raw({ type: "application/json" }), async (req, res) => {
  try {
    const event = await verifyWebhook({ body: req.body.toString("utf8"), signature: req.get("Harbor-Signature"), secret: process.env.HARBOR_WEBHOOK_SECRET! });
    await queue(event);
    res.sendStatus(204);
  } catch {
    res.sendStatus(400);
  }
});
```

Give it the body exactly as it came, before anything reads it as JSON. It refuses a wrong signature and a message older than five minutes.

In another language: `Harbor-Signature` is `t=1900000000,v1=5f3c...`. Compute HMAC-SHA256 over `t`, a dot and the body, with the whole secret as the key, and compare its hex with `v1` in constant time. While a secret is being changed there are two `v1`, and one of them has to fit.

## Rules to live by

- Answer within ten seconds with a 2xx, and do the work afterwards.
- The same event can come twice. `Harbor-Id` is the same both times, so keep the ones you have done.
- Events can come out of order. Ask the API how things are now.
