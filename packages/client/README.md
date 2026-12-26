# @harborforclubs/client

A typed client for the API of a [Harbor](https://github.com/CoderHelm/harbor) install. No framework. Runs in browsers and in Node 20 or later.

Not on npm yet: do not install it by name until this page says you can. [Build it from the repository](https://github.com/CoderHelm/harbor/blob/main/docs/spec/11-developers.md) for now.

```ts
import { ask, createHarbor } from "@harborforclubs/client";

const harbor = createHarbor({ url: "https://harbor.example.com", key: "hbp_...", redirect: "https://www.example.com/account" });

const clubs = await ask(harbor.api.GET("/v1/public/clubs"));

await harbor.signIn.finish(); // when the page loads
if (!harbor.signIn.signedIn) await harbor.signIn.start(); // when a member presses Sign in
const me = await ask(harbor.api.GET("/v1/me"));
```

A change is tried again when the network drops, always with the same `Idempotency-Key`. Anything that does not work throws a `HarborError` with a `type` for your program and a `detail` for the person.

`createHarborServer({ url, secretKey })` is for servers, and `verifyWebhook` from `@harborforclubs/client/webhooks` checks what Harbor sends you.

The whole guide is in [Building on Harbor](https://github.com/CoderHelm/harbor/blob/main/docs/spec/11-developers.md).
