# The API

Every route, field and answer is in the reference of your Harbor at `/v1/reference`. This page is about what they all share.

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

## Errors

A problem is `application/problem+json`:

```json
{ "type": "invalid", "status": 422, "detail": "Choose today or a later day.", "field": "starts_on" }
```

Show `detail` to a person. Let your program look at `type`, and accept types you do not know.

| Status | Type | Means |
|---|---|---|
| 400, 422 | `invalid` | Something you sent is not right. `field` says what |
| 400 | `key_needed` | What moves money or changes what is owed needs an `Idempotency-Key` |
| 401 | `signed_out` | No key or token, or one that has ended |
| 401 | `site_key_needed`, `key_unknown` | The publishable key is missing or wrong |
| 403 | `forbidden`, `scope_needed` | Not something this key or sign-in was given |
| 403 | `origin_refused` | The page is not on one of the app's origins |
| 403 | `join_closed` | The app does not take new members |
| 404 | `not_found` | There is none, or none that you may see. It does not say which |
| 409 | `still_paying` | Another plan was chosen before and its page to pay is not closed. `/v1/me/memberships` has it as `waiting`: go on with `POST` to its `payment-page`, or give it up with `DELETE` |
| 409 | `on_its_way` | A payment is on its way, so it cannot be given up now |
| 409 | `not_waiting` | It does not wait for a payment any more |
| 409 | `conflict` | It does not fit with how things are, such as a class that just filled |
| 412 | `stale` | Somebody changed it since you read it |
| 422 | `key_reused` | The same `Idempotency-Key` came with another request |
| 429 | `too_many` | Wait for `Retry-After` seconds |
| 501 | `not_ready` | This Harbor does not have that part yet |

`/v1/oauth/token` also has `error` and `error_description`, which OAuth libraries read.

## Doing it once

Send an `Idempotency-Key` with every change: a new random one for each thing a person means to do, and the same one when you try that again. Harbor then does it once and gives the same answer each time, for 24 hours. Joining, changing a membership and asking for a page to pay on are refused without one. The client sends it by itself.

A change to something you read takes its `version` in `If-Match: "3"`.

## Limits

| Caller | Requests |
|---|---|
| A publishable key, for each visitor | 120 a minute |
| A publishable key, all visitors | 6000 a minute |
| A member | 120 a minute |
| Signing in, for each visitor | 60 a minute, and 5 codes to one email in 15 minutes |

Answers say how you stand:

```
RateLimit-Policy: "member";q=120;w=60
RateLimit: "member";r=117;t=42
```

`r` is what is left and `t` the seconds until it starts again. Public answers may be kept for a minute, so let the browser do that.

## Pages

A long list has `next`. Send it as `after` for the page that follows. `null` is the end. `limit` goes to 100.

## Money, days and times

Money is a whole number in the currency's smallest unit: `28900` and `USD` is $289.00. A day is `2030-01-07`, at the club. A time is in UTC, and the club's `time_zone` says how to show it.

## Browsers

Harbor answers only the origins of your apps, one by one. It never answers all origins and never takes cookies from another site.

## Versions

`/v1` is a promise. Within it we add fields, routes and values, and take none away, so ignore what you do not know. Something on its way out is marked in the reference and answers with `Deprecation` and `Sunset` headers for at least twelve months. Anything that would break you becomes `/v2`, beside `/v1`.
