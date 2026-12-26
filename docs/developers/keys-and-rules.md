---
menu: Keys, paging and repeats
description: What holds for every route: how to sign in, what a key may do, how to repeat safely, and how to read long lists.
order: 30
also: authentication auth api key token header scope idempotency retry pagination cursor etag version money dates
---

# Keys, permissions, repeats and pages

What is on this page holds for every route of the API.

## Keys

Send your key in the header `X-Api-Key`:

```sh
curl -H "X-Api-Key: $HARBOR_KEY" $HARBOR/v1/clubs
```

Make one under **Settings**, **API keys**. Say what it is for, what it can do, for which clubs and until when. You see the key once, because Harbor does not keep it. To stop a key, press **Turn off** beside it. It stops at once.

![Making a key: what it is for, how long it works and the clubs](../images/key-wide-light.webp)

Everything a key does is under **Activity**, with its name.

## Permissions

A key has the permissions you give it, at the clubs you give it. Give it as few as it needs. Each route in the reference says what it asks for. Without it the answer is `403`.

| Permission | What it allows |
| --- | --- |
| `people.read` | See members and contact details |
| `people.write` | Edit members, families and blocks. With `memberships.write` also companies |
| `memberships.read` | See memberships |
| `memberships.sell` | Sell and freeze memberships |
| `memberships.write` | Change terms, prices and end memberships |
| `accounts.read` | See one member's balance, bills and payments, without the provider's numbers and words |
| `billing.read` | See billing for the whole club, with what `accounts.read` allows |
| `billing.books` | See the books |
| `billing.write` | Send bills and take payments, also from a card on file |
| `billing.refund` | Give money back, up to the limit of the club |
| `schedule.read` | See the schedule |
| `schedule.write` | Change the schedule |
| `bookings.write` | Book, cancel and check in |
| `desk.use` | Work at the front desk: entries, guests, sales and drawers |
| `access.manage` | Change who may come in, doors and machines, and what a desk sells |
| `documents.read` | See signed papers |
| `documents.write` | Ask for signatures, and add or take off files |
| `messages.send` | Write and send messages |
| `webhooks.manage` | Choose the addresses that hear events |
| `imports.run` | Move data in |
| `export.read` | Take a copy of everything |
| `audit.read` | See activity |
| `reports.read` | See reports about whole clubs. Each also asks for the permission of what it counts, and a list of members for `people.read`. The hours of coaches need this or `schedule.write` |
| `staff.manage` | See staff and roles |
| `settings.manage` | See keys and sign-in |
| `health.read` | See answers about health. Only an administrator can give it to a key |

**Some things a key can never do**, whatever it was given: invite staff, change roles, make keys, change how people sign in, start an update, approve or start a billing run, approve a write off, change the payment provider, take back sold items, put a sale on an account, change who pays for a membership, go against the terms of one, give rights over somebody, correct an email, change a birth date that is set, make an adult of a child, confirm an email or a right, or make a child of somebody whom others hold rights over. The reference says so at each of these routes.

An import is no way around this. What a key loads is written, but rights over somebody, any email for a person who holds such rights, and whatever changes who counts as an adult [wait for a person](../moving-in.md#4-load). Anybody else can get their first email or another one from an import. They act for nobody with it until a person says that the email is theirs. The same goes for freezing or ending a membership that others are on. `decided` on a contact tells whether somebody did, and `unconfirmed` on a right that nobody has confirmed yet. `GET /v1/emails-to-confirm` lists those who wait for either, for a key with `people.read` and `people.write`. Each email from an import is in the member's history.

## Repeat a request safely

When no answer comes, you cannot know whether the change was made. Send an `Idempotency-Key` with each change, and the same one again when you repeat it:

```sh
curl -X POST $HARBOR/v1/bookings \
  -H "X-Api-Key: $HARBOR_KEY" \
  -H "Idempotency-Key: 7c1e6f0a-booking-41" \
  -H "Content-Type: application/json" \
  -d '{"session_id": "...", "person_id": "..."}'
```

- A repeat within 24 hours gets the first answer, and nothing happens twice.
- Any text of up to 200 characters will do. Use a new one for each thing you want done.
- The same one with a different request is refused with `key_reused`.
- **Where money moves it is not optional.** Taking a payment, selling or changing a membership and the like are refused without it, with `key_needed`.

## Avoid overwriting changes

A record has a `version`. Send the one you read in `If-Match`, and your change is made only if nobody was faster:

```sh
curl -X PATCH $HARBOR/v1/people/$PERSON \
  -H "X-Api-Key: $HARBOR_KEY" \
  -H 'If-Match: "3"' \
  -H "Content-Type: application/json" \
  -d '{"preferred_name": "Jun"}'
```

If somebody changed the record in between, the answer is `412` and nothing is written. Read it again and repeat your change. Fields you leave out stay as they are.

## Page through a list

Long lists come in pages. Send `next` from the answer as `after`, until `next` is `null`:

```js
let after = "";
do {
  const { people, next } = await harbor(`/v1/people?limit=100&after=${encodeURIComponent(after)}`);
  for (const person of people) console.log(person.last_name);
  after = next;
} while (after);
```

`limit` says how many you want at a time. Keep `next` as it is: what is in it can change.

## Dates, times and money

- An **amount** is a whole number in the smallest unit of its currency, in a field that ends in `_minor`. `12900` with `USD` is 129 dollars.
- A **date** such as a birth date is `2030-01-31`, without a time.
- A **time** is in UTC, such as `2030-01-15T14:00:00Z`. Classes also have `starts_local`, the time on the club's own clock.
- An **id** is a UUID. A field without a value is `null`.

## OpenAPI description

A running Harbor describes its own API at `/v1/openapi.json`, for tools that make a client from it. The one for this version is [openapi.json](https://harborforclubs.com/openapi.json).
