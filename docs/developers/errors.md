---
menu: Errors and what to do
description: Every kind of refusal the API can answer with, why it comes, and what your program should do.
order: 40
also: error status code problem json 400 401 403 404 409 412 422 428 500 rate limit too many requests failure
---

# Errors, and what to do

Every refusal has the same shape. `detail` is a sentence you can show to a person. `type` is for your program and does not change. `field` names the field at fault, when there is one.

```json
{
  "type": "invalid",
  "status": 422,
  "detail": "This is needed.",
  "field": "first_name"
}
```

When a request is refused, nothing was changed.

## 400

`key_needed`: the route moves money or changes what somebody owes, and came without an `Idempotency-Key`. Send one. [Why](keys-and-rules.md#repeat-a-request-safely).

## 401

`signed_out`: there is no key, or it was turned off or has run out. Look at the header `X-Api-Key`. Sending it again does not help. In an app, the member's sign-in has ended: show the button to sign in.

`site_key_needed`, `key_unknown`: the publishable key in `X-Harbor-Key` is missing or wrong. Copy it again from Harbor.

## 403

| `type` | Why | What to do |
| --- | --- | --- |
| `forbidden` | The key does not have the permission, or not for this club. Or the route is only for people | Give the key what it needs. The route in the reference says what. |
| `scope_needed` | The member did not agree to this when they signed in | Ask for it when they sign in. [What an app may ask for](sign-in.md#what-an-app-may-ask-for) |
| `origin_refused` | The page is not on one of the addresses of your website | [Add the address](your-club.md) in Harbor |
| `join_closed` | People cannot join through this app | Tick **New people can join through it** in Harbor |
| `prove_again` | A person has to have signed in within the last ten minutes | Only for programs that act for a person in a browser. |

A `403` that is not JSON comes from the firewall in front of Harbor on AWS. One address may send 3,000 requests in five minutes. Wait, and ask less often.

## 404

`not_found`: nothing has that id, or your key may not see it. Look at the id and at the clubs of the key.

## 409

`conflict`: it cannot be done as things are now, such as booking somebody twice. `detail` says why. Show it. Do not repeat the request without a change.

For a member the refusals have types of their own, so that your page can say what to do next:

| `type` | Why |
| --- | --- |
| `class_full` | No place is left |
| `already_booked` | They have a place already |

More can come, so show `detail` for one you do not know.

`terms`: the terms of the plan say no. A person can decide to do it anyway.

## 412

`stale`: somebody changed the record since you read it. Read it again, look at whether your change still makes sense, and send it with the new version.

## 422

`invalid`: a field is missing or wrong. `field` says which one. Show `detail` beside it.

`key_reused`: this `Idempotency-Key` was used for another request. Use a new one for each thing you want done.

## 428

`version_needed`: the route needs `If-Match`. Read the record first and send its `version`. [How](keys-and-rules.md#change-only-what-you-have-read).

## 429

`too_many`: too many requests from one visitor, one member or one key. Wait for the seconds in `Retry-After`. `RateLimit` says with every answer how many are left. [The limits](limits.md).

## 500

`broken`: a fault in Harbor. Nothing was changed. Try again after a few seconds, with the same `Idempotency-Key`. If it stays, [open an issue](https://github.com/CoderHelm/harbor/issues) with the time and the route, and without any member's data.

## 501

`not_ready`: this Harbor was started without a source for these answers. It comes only on `/v1/public` and `/v1/me`. `./dev` and `harbor serve --sample-parts` answer with invented classes, plans and bills.

## In TypeScript

The client throws a `HarborError` with the same `type`, `status`, `detail` and `field`. Without a network its type is `offline`.

```ts
import { HarborError, ask, createHarborServer } from "@harborforclubs/client";

const harbor = createHarborServer({ url: process.env.HARBOR_URL!, secretKey: process.env.HARBOR_KEY! });
try {
  const found = await ask(harbor.api.GET("/v1/people", { params: { query: { search: "moss" } } }));
} catch (e) {
  if (e instanceof HarborError && e.type === "forbidden") {
    // the key was not given people.read
  }
}
```
