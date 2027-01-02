---
menu: Errors
description: Every kind of refusal the API can answer with, why it comes, and what your program should do.
order: 40
also: error status code problem json 400 401 403 404 409 412 422 428 429 500 rate limit too many requests failure
---

# Errors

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

`signed_out`: there is no key, or it was turned off or has run out. Look at the header `X-Api-Key`. Sending it again does not help.

## 403

| `type` | Why | What to do |
| --- | --- | --- |
| `forbidden` | The key does not have the permission, or not for this club. Or the route is only for people | Give the key what it needs. The route in the reference says what. For a route that is only for people no permission helps. |
| `needs_person` | The files change what members pay at a club that Harbor charges | Ask a person to open the import and load it. Nothing was loaded. |
| `prove_again` | A person has to have signed in within the last ten minutes | Only for programs that act for a person in a browser. |
| `directory_needed` | The person's role counts only after a sign in with the company directory | Only for programs that act for a person in a browser. |
| `emergency` | The emergency administrator can only repair how staff sign in | Only for programs that act for a person in a browser. |

A `403` that is not JSON comes from the firewall on AWS, because the request looked like an attack. This can happen when the address or the query contains SQL, HTML or a file path. Send such text in the body.

## 404

`not_found`: nothing has that id, or your key may not see it. Look at the id and at the clubs of the key.

## 409

`conflict`: it cannot be done as things are now, such as booking somebody twice. `detail` says why. Show it. Do not repeat the request without a change.

`no_price`: the plan has no published price for that club on that day, so it cannot be sold there. `GET /v1/plans-for-sale` lists the ones that can.

`price_changed`: a newer price was published since you looked at a sale, a change of plan or a move to another club. Ask for the preview again, show the new price, and send its `plan_price` back as `shown`. For a joining fee, send the `amount_minor` of `joining_fee` back as `shown_joining_fee`.

`full`: no place is left in the class, or on its waitlist. Offer the waitlist or another class.

`sign_first`: somebody has to sign a document before this class is booked. For a member, ask for the page with `POST /v1/me/sign-links` and the `class_id`, and book again when it is signed. Staff get the same with `422`. They make a link with `POST /v1/people/{id}/sign-links` and `before`.

`in_use`: another request held the same record for ten seconds, as in a rush for one class. Nothing was changed. Wait for as many seconds as the header `Retry-After` says and send the same request again, with the same `Idempotency-Key`.

`look_first`: a change of a region gives or takes roles, and that is not what was looked at. [Look again](regions.md#move-clubs-into-a-region).

`terms`: the terms of the plan say no. A person can decide to do it anyway.

## 412

`stale`: somebody changed the record since you read it. Read it again, look at whether your change still makes sense, and send it with the new version.

## 422

`invalid`: a field is missing or wrong. `field` says which one. Show `detail` beside it.

`key_reused`: this `Idempotency-Key` was used for another request. Use a new one for each thing you want done.

## 428

`version_needed`: the route needs `If-Match`. Read the record first and send its `version`. [How](keys-and-rules.md#avoid-overwriting-changes).

## 429

`too_many`: too many requests or codes in a short time. Wait as many seconds as the header `Retry-After` says. One address can send 60,000 requests in five minutes, and 6,000 for signing in, codes and links.

## 500

`broken`: a fault in Harbor. Send the same request again after a few seconds, with the same `Idempotency-Key`, and it is done once at most. If it stays, [open an issue](https://github.com/CoderHelm/harbor/issues) with the time and the route, and without any member's data.

## 503

`busy`: every connection to the database is taken. Wait for as many seconds as the header `Retry-After` says and send the same request again, with the same `Idempotency-Key`. It is done once at most.

`still_checking`: the club's current system may have done it, and Harbor is finding out. Do not ask with a new `Idempotency-Key`. The old one tells how it stands. The same type comes with `409` when somebody asks for something else about the same person or booking in the meantime.

`too_long`: the database stopped a question after 25 seconds. Ask for less at once, such as fewer days. A change may be sent again as it is, with the same `Idempotency-Key`.

`/v1/ready` answers with `503` and `{"ok": false}` while Harbor cannot read its database.
