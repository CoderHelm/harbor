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

Make one under **Settings**, **API keys**. Give it the name of the program, a day it expires, its clubs and its permissions. A new key starts with one club and can only see the schedule. Tick more only when the program needs it. You see the key once, because Harbor does not keep it. To stop a key, press **Turn off** beside it. It stops at once.

![Making a key: its name, when it expires and the clubs](../images/key-wide-light.webp)

A key that can change something or see something sensitive needs a last day, at most one year away. Make a new one before that day and swap it in. Any other key can go without. The form marks what is sensitive. A key made before this rule keeps working until you turn it off, and the list shows it with **No end date**.

Everything a key does is under **Activity**, with its name.

## Permissions

A key has the permissions you give it, at the clubs you give it. A club that joins a region later is not added to it. Give it as few as it needs. Each route in the reference says what it asks for. Without it the answer is `403`.

A key gets only what you tick. With `people.write` alone it can add people and not read them, which suits a form on a website. `seen_with` in `GET /v1/keys/permissions` names what a key needs as well to see what it changes.

| Permission | What it allows |
| --- | --- |
| `people.read` | See members and contact details |
| `people.write` | Edit members, families and blocks |
| `memberships.read` | See memberships, and preview a sale or a change |
| `accounts.read` | See one member's balance, bills and payments, without the provider's numbers and words |
| `billing.read` | See billing for the whole club, with what `accounts.read` allows |
| `billing.books` | See the books |
| `billing.write` | Send bills to accounts that Harbor does not charge by itself, and record cash, checks and wires |
| `schedule.read` | See the schedule |
| `schedule.write` | Change the schedule |
| `bookings.write` | Book, cancel and check in |
| `desk.use` | See the front desk: who came in, sales and stock. Count the stock, write down deliveries, and make guest passes |
| `access.manage` | See entry rules, doors and machines, and add a door. With `desk.use` as well, a key can list the desks and what they sell |
| `documents.read` | See signed papers |
| `documents.write` | Ask for signatures, and add or take off files |
| `messages.send` | Write and send messages |
| `webhooks.manage` | Choose the addresses that hear events |
| `imports.run` | Move data in. What changes what somebody pays at a club that Harbor charges is loaded by a person |
| `export.read` | Take a copy of everything. A person with it exports lists, and needs `settings.manage` as well for the copy |
| `audit.read` | See activity |
| `reports.read` | See reports about whole clubs. Each also asks for the permission of what it counts, and a list of members for `people.read`. The hours of coaches need this or `schedule.write` |
| `staff.manage` | See staff and roles |
| `settings.manage` | See keys and sign-in |
| `health.read` | See answers about health. Only an administrator can give it to a key |

## What only a person can do

A key stands for a program, never for a person. So it cannot do what a member or a colleague has to answer for. These routes answer a key with `403` and `Only a person who signed in can do this. A key cannot.`, before anything is written:

- **Memberships.** Selling one, and every change to one: freeze, end, plan, price, people and who pays, and going against the terms. Undoing a change, and price increases.
- **Taking money.** Charging a card or bank account on file, charging a debt, a card reader, paying with a gift card, installments, and which payment method is charged. Marking a payment as reviewed.
- **Giving money back.** Refunds, credit, credit notes, gift cards as a present, waiving a fee, and keeping money that came twice as credit.
- **What somebody owes.** Billing a booking fee, merging two people, companies with their agreements and lists, tax and the other billing settings, and who shares a bill.
- **The club itself.** Its name and address, staff, roles, regions, keys, how staff sign in, the emergency administrator, the steps of setting Harbor up, updates, billing runs, switching on monthly billing by itself, confirming an amount or a price far above the usual, write offs, the payment provider, how messages leave, and how long papers are kept.

A key can preview a sale or a change, record a payment that was taken elsewhere, and pause the monthly billing. A machine at a door reads codes with [a key of its own](../spec/04-api-and-events.md#permissions), not with an API key.

Where it depends on the account, the answer is `403` too, and says why:

- **A bill.** A key can send one only for an account that is billed by invoice. Harbor charges the others by itself, so a person has to make the bill.
- **A gift card.** The same goes for one that is put on a bill. An account with credit needs a person, because the credit would pay for the card.
- **A promise to pay.** On an account that is charged automatically, a key can give more time and not less.
- **Cash beside another payment.** While a card or bank payment has no final answer, a key records no cash, check or wire for the account. The answer is `409`, also with `even_if_open`, and `open_reason` is refused with `403`.
- **A way to pay.** A key can start storing a card. For a bank account, send the payer a link, so that they agree to it themselves.

A key never exports what Harbor holds about one person. `POST /v1/people/{id}/export` and the file it makes are for a person who signed in within the last ten minutes, with `export.read` and `health.read` at every club. A key gets `403`.

These files too are only for a person with such a sign in: `GET /v1/payroll.csv`, `GET /v1/clubs/{id}/proving/methods.csv`, `GET /v1/clubs/{id}/moving/to-send.csv`, and the lists of payers, bills, shared bills and changes under `/v1/moves/{id}/turns/{turn}/`. A program that pays the coaches reads the same numbers from `GET /v1/payroll`.

What a key reads about an import has file, line, number and reason, and no name, email or phone number. The rows and values of the files are shown to a person only.

What `memberships.sell`, `memberships.write`, `memberships.except` and `billing.refund` are for takes a person, so no key can be given them. Neither can `schedule.own` and `schedule.away`, with which a coach sees their own classes and says when they are away. With `schedule.write` a key can write down that a coach is away and settle the classes, but it never reads why.

## At the front desk

| | A key with the right | A person |
| --- | --- | --- |
| Coming in | Reads entries, guests and who waits. Makes a guest pass | Scans, lets in or turns away, undoes an entry, and reads the entry code of a member |
| Sales and money | Reads sales and drawers | Sells, asks how a sale ended, takes a payment, takes items back, opens and counts a drawer |
| Stock | Counts it, and writes down deliveries | Sets prices, adds and retires items, writes off, and moves stock to another club |
| Doors | Reads the rules and the doors, and adds a door | Changes the rules, cards and machines, and closes a door |
| Papers | Asks for a signature, adds files, and writes down papers signed in the system before | Says that somebody is an adult or may sign for a child, and approves a text |
| Messages | Writes and sends them | Decides how they leave and in whose name |

A paper that a key writes down names the key, and says that it was signed elsewhere. It cannot be dated after today, and a key adds none for a text the person signed in Harbor.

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
- **Where money moves it is not optional.** Recording a payment, sending a bill and the like are refused without it, with `key_needed`.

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
- A **time** is in UTC, such as `2030-01-15T14:00:00Z`. Classes also have `starts_local`, the time on the club's own clock. To turn another time into the club's own, use `GET /v1/clubs/clocks` and not the time zones of your own software, which may be older.
- An **id** is a UUID. A field without a value is `null`.

## OpenAPI description

A running Harbor describes its own API at `/v1/openapi.json`, for tools that make a client from it. The one for this version is [openapi.json](https://harborforclubs.com/openapi.json).
