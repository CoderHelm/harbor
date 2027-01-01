---
menu: Get events at your own address
description: Get notified about changes on your server, and verify that a call came from Harbor.
order: 90
also: webhook signature hmac secret event callback push
---

# Webhooks

Harbor can tell your server when something changes. Add the address in Harbor, choose the events, and keep the secret it shows once. It begins with `hbs_`.

An event contains what changed and its ID, never the details. Get those from the API.

## Verify every message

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

Pass it the raw body, before anything parses it as JSON. It rejects a wrong signature and any message older than five minutes.

In another language: `Harbor-Signature` is `t=1900000000,v1=5f3c...`. Compute HMAC-SHA256 over `t`, a dot and the body, with the whole secret as the key, and compare its hex with `v1` in constant time. While a secret is being changed, there are two `v1` values, and one of them has to match.

## Handle events safely

- Answer within ten seconds with a 2xx, and do the work afterwards.
- The same event can arrive twice. `Harbor-Id` is the same both times, so store the ones you have handled.
- Events can arrive out of order. Get the current state from the API.
