# 4. API and events

## API rules

| Subject | Rule |
| --- | --- |
| Address | Every route starts with `/v1`. JSON in and out. The description is served at `/v1/openapi.json` and generated from the code |
| Who is calling | A staff session cookie, or a key in `X-Api-Key`. Member tokens arrive with member sign-in |
| Changes | `POST` and `PATCH` accept `Idempotency-Key`. The same key with the same body returns the first answer. The same key with a different body gets `422`. A repeat while the first still runs waits and gets the same answer. Whatever moves money or changes what somebody owes is refused with `400` and `key_needed` when it has no key. The answer is kept for a day without its secrets: a gift card's code or an address to store a card is in the first answer only, and a repeat has `null` there and `shown_once` |
| Record versions | A read returns `ETag`. A change sends it back in `If-Match`. A stale version gets `412` |
| Errors | `application/problem+json` as in RFC 9457, with a stable `type`, a plain `detail` and the field at fault |
| Lists | `limit` and `after`. The answer carries `next` when there is more |
| Formats | Times in ISO 8601 UTC, dates as `YYYY-MM-DD`, money as `amount_minor` and `currency` |
| Compatibility | Within `/v1` fields are only added. Removing or changing one needs `/v2`, with the old version kept for at least twelve months |

A read only GraphQL endpoint for screens that need many related records is planned. Changes will always go through the routes above, so there is one path to audit.

## Permissions

A key names what it may do, and for which clubs. Staff roles use the same names. The whole list is in the answer of `GET /v1/roles`. A list shows only what belongs to the clubs a caller has, and a record of another club is `404`.

| Permission | Allows |
| --- | --- |
| `people.read`, `people.write` | Reading and changing people, households and notes |
| `content.read` | Reading what is published. For staff, also the drafts |
| `content.write` | Writing drafts and adding images. What every club shows takes it at every club |
| `content.publish` | Approving, publishing and calling off, at every club the record is for |
| `schedule.own` | For a coach: their own day, who is booked in the classes they teach, checking those people in, and taking cover |
| `memberships.read`, `memberships.write` | Reading memberships and what is planned, and selling, changing and undoing |
| `billing.read`, `billing.write` | Seeing billing, and billing, charging and taking payments |
| `billing.refund` | Refunds and credit above the club's limit, and approving a write off |
| `schedule.read` | Reading the timetable, rosters, instructors, seasons and programs of the clubs it covers |
| `schedule.write` | Planning, publishing, moving and cancelling, instructors with their pay, seasons, programs and rentals |
| `bookings.write` | Booking, cancelling, checking in and enrolling |
| `health.read` | Reading answers about health and opening private files. A key gets it only from someone who may do everything |
| `imports.run` | Checking and running imports |
| `imports.deliver` | Handing over the files of one system. Harbor makes such a key itself |
| `export.read` | Taking all data out |
| `audit.read` | Reading the audit log |
| `staff.manage` | Inviting staff and giving roles, never more than one holds |
| `settings.manage` | Sign-in providers, keys, session times, updates and how a club bills |

The `type` of an error says when a session needs something: `signed_out`, `locked` after a time without use, `checking` while the directory is asked, `no_role`, and `prove_again` for the most serious actions.

Inviting staff, roles, providers and keys take a person. A key is refused there, whatever it was given.

In a move, a key delivers files and reads. Switching, going back, saying that the other system stopped, letting Harbor charge, saying that nobody shares a bill, that somebody was never billed or that Harbor is right about a payer or a price, excusing a row and passing a gate take a person who signed in a moment ago. A key gets `403`.

## Events

Every change writes one row to `outbox_event` in the same transaction. Either both exist or neither does. On AWS each event is then put on the EventBridge bus named in the outputs of the stack, where a rule can send it to a queue, a function or another account.

```json
{
  "id": "0193c1f0-7a10-7000-8000-000000000001",
  "type": "person.updated",
  "version": 1,
  "occurred_at": "2030-01-15T14:02:11Z",
  "subject": { "type": "person", "id": "0193c1f0-7a10-7000-8000-0000000000aa" },
  "sequence": 4,
  "actor": { "kind": "staff", "id": "0193c1f0-7a10-7000-8000-0000000000bb" },
  "data": { "changed": ["preferred_name"] }
}
```

- Delivery is at least once. A reader ignores an `id` it has handled.
- Order is not promised. A reader keeps the highest `sequence` it has applied for a subject and drops anything older.
- An event carries ids and the names of fields that changed. It carries no name, email, address or card detail. A reader that needs more asks the API with its own key.
- A version of an event only gains optional fields.
- An import writes one `import.finished` event, and not one per row. A reader that needs the rows asks for an export or reads the API.

- `content.published` says that a version was published and from which date. `content.in_effect` says, once for each club, that its day has come there. A website that keeps its own copy listens for the second.

### The price of a sale

A preview of a sale, of a change of plan or of a move that takes the price of the new club gives a `plan_price`: the published price from that day on, any lower price at first and until when, and the versions it was taken from. Send it back as `shown` to save. It is compared with what is published at that moment. If what somebody would pay is not the same, nothing is saved, and the answer is a 409 of the type `price_changed`. A plan with no published price for the club and day is a 409 of the type `no_price`. `GET /v1/plans-for-sale` lists the plans of a club on a day with their prices, and says why one has none. The versions stay with the membership.

### Published content

`GET /v1/published` answers what a club sells and says today, for its website and apps. A key with only `content.read` can call it and sees nothing that is not published. Prices come with it when one club is asked about. Codes, accounts and notes for staff never do.

- Running text comes as blocks and again as safe HTML.
- Each answer has an `ETag`. Send it back in `If-None-Match` and an answer with nothing new is an empty `304`.
- An answer may be kept for a minute, and never past midnight at the club, when another version may start.
- `GET /v1/published/images/{id}/{width}` is open to anyone, so a page can point at it. It knows only images that something published shows.
### Events about memberships and people

| Type | When |
| --- | --- |
| `membership.joined` | One was sold |
| `membership.change_made` | A change was made or planned. `data` has its `kind` and `effective_on` |
| `membership.change_applied` | Its day came |
| `membership.change_undone`, `membership.change_passed_over` | It was undone, or the membership had ended by then |
| `membership.state_changed` | From and to `pending`, `active`, `frozen` or `ended`, with the day |
| `price_increase.committed`, `price_increase.dropped` | A price increase was decided |
| `person.merged` | Two records became one. `data` has `kept_id` and `gone_id`, and the API goes on answering to both. A place or an enrollment that both had is there once afterwards: the other is told as `booking.cancelled` or `enrolment.cancelled` with the `kept_id` of the one that stays, so nobody has to hear that a class was cancelled |
| `person.blocked`, `person.unblocked`, `household.changed`, `relationship.changed`, `company.added`, `company.changed` | As they say |

A reader that keeps its own copy of members needs `person.merged`.

### What a move tells

| Event | Written when |
| --- | --- |
| `import.held`, `import.late` | A delivery looks odd and waits for a person, or none came in twice the expected time. The second is written once for each silence |
| `move.started`, `move.closed` | A club's move begins and ends |
| `move.gate_passed_over` | A club may switch without one of the five gates |
| `move.billing_compared` | A month was compared |
| `move.switched`, `move.rehearsed`, `move.returned` | Harbor runs a club, some people or some classes, practised it, or gave them back |
| `move.off_billing_confirmed` | Somebody let Harbor charge these payers, after the old system stopped and a later import agreed. Harbor may charge from here |

### What the schedule tells

| Event | Written when |
| --- | --- |
| `session.created`, `session.published`, `session.changed`, `session.cancelled` | A session is planned, opened, moved or called off |
| `booking.made`, `booking.waiting`, `booking.promoted`, `booking.cancelled` | Somebody has a place, waits, moves up, or gives it back. A session that is called off writes one `booking.cancelled` for each person |
| `booking.session_changed` | The time, room or instructor changed for somebody booked. One for each person, with what changed |
| `booking.attended`, `booking.missed` | Somebody came or did not |
| `booking.fee_waived` | The fee for a late cancel or a no show was let go. With `credit_note_id` when it was billed already |
| `enrolment.made`, `enrolment.waiting`, `enrolment.promoted`, `enrolment.cancelled` | The same for a program |
| `cover.asked`, `cover.taken`, `cover.withdrawn` | A session is offered to those who can take it, and who took it |
| `instructor.qualification_expiring` | A qualification runs out soon. Written once |
| `rental.asked`, `rental.answered` | Somebody asks for a room, and gets an answer |

Harbor does not send messages yet. These events are what a message will start from.

### Webhooks

Planned. Each delivery is a `POST` of the event, signed with HMAC SHA-256 over the time and the body. An answer in the 200s within ten seconds counts as delivered. Anything else is tried again with growing gaps for about a day, and staff can send any delivery again.
