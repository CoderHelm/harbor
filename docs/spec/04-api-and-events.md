# 4. API and events

## API rules

| Subject | Rule |
| --- | --- |
| Address | Every route starts with `/v1`. JSON in and out. The description is served at `/v1/openapi.json` and generated from the code |
| Who is calling | A staff session cookie or a secret key in `X-Api-Key` |
| Changes | `POST` and `PATCH` accept `Idempotency-Key`. The same key with the same body returns the first answer. The same key with a different body gets `422`. A repeat while the first still runs waits and gets the same answer. Whatever moves money or changes what somebody owes is refused with `400` and `key_needed` when it has no key. The answer is kept for a day without its secrets: a gift card's code, an address to store a card or a link to sign is in the first answer only, and a repeat says so |
| Record versions | A read returns `ETag`. A change sends it back in `If-Match`. A stale version gets `412` |
| Errors | `application/problem+json` as in RFC 9457, with a stable `type`, a plain `detail` and the field at fault. When another request holds the same records for ten seconds, the answer is `409` and nothing was changed: send it again |
| Lists | `limit` and `after`. The answer carries `next` when there is more. [Long lists](../developers/long-lists.md) also take `scope`, `search`, `where` and `sort` |
| Formats | Times in ISO 8601 UTC, dates as `YYYY-MM-DD`, money as `amount_minor` and `currency` |
| Limits | Routes for other sites count requests and answer with `RateLimit` and `RateLimit-Policy`, and `429` with `Retry-After` over the limit |
| Compatibility | Within `/v1` fields are only added. Removing or changing one needs `/v2`, with the old version kept for at least twelve months |

Every change goes through these routes, so there is one path to audit.

## Permissions

A key names what it may do, and for which clubs. Staff roles use the same names. The whole list is in the answer of `GET /v1/roles`. A role that may change something may also see it: saving a role adds the reading permissions that `seen_with` in the same answer names, and the answer and the audit log hold the full list. Nothing is added to a key. A list shows only what belongs to the clubs a caller has, and a record of another club is `404`.

| Permission | Allows |
| --- | --- |
| `people.read`, `people.write` | Reading and changing people, households and notes |
| `content.read` | Reading what is published. For staff, also the drafts |
| `content.write` | Writing drafts and adding images. What every club shows takes it at every club |
| `content.publish` | Approving, publishing and calling off, at every club the record is for |
| `schedule.own` | For a coach: their own day, who is booked in the classes they teach, checking those people in, and taking cover |
| `schedule.away` | For a coach: saying that they are away, and asking others to take their classes. For a person only: no key can be given it |
| `desk.use` | Checking people in, selling, counting the stock and the drawer they opened themselves. A key reads, counts the stock, writes down deliveries and makes guest passes |
| `access.manage` | Entry rules, cards, desks, doors and machines, what a desk sells and how it can be paid. A person with it also reads the lists of desks and of items, without sales, stock movements or entries. A key reads entry rules, cards and machines and adds a door, and needs `desk.use` for those lists |
| `documents.read`, `documents.write` | Reading signed copies and letters, and changing templates and what must be signed |
| `messages.send` | Sending messages, and choosing what is sent and when |
| `webhooks.manage` | Webhook addresses, their secrets and their deliveries |
| `memberships.read` | Reading memberships and what is planned, and previewing a sale or a change |
| `memberships.sell` | Selling at the price of the plan, freezing by the terms, ending a freeze, and undoing a freeze. Never for a key |
| `memberships.write` | Every other change and undoing it, a price or a freeze fee set by hand, and price increases. It does not include selling or freezing. Never for a key |
| `memberships.except` | Going against the terms, `waive`, beside the permission for the change. Never for a key |
| `accounts.read` | Seeing the balance, bills and payments of one member |
| `billing.read` | Seeing billing for the whole club: lists, totals, runs, payouts, and who owes. It includes `accounts.read` |
| `billing.write` | Billing, charging and taking payments. For what is about the whole club a person also needs `billing.read`. A key bills accounts that Harbor does not charge by itself, and records what was paid elsewhere |
| `billing.books` | Seeing the entries in the books behind a payment, a payout or an invoice |
| `billing.refund` | Refunds and credit above the club's limit, and approving a write off or a run. Never for a key |
| `schedule.read` | Reading the timetable, rosters, instructors, seasons and programs of the clubs it covers |
| `schedule.write` | Planning, publishing, moving and cancelling, instructors with their pay, seasons, programs and rentals |
| `bookings.write` | Booking, cancelling, checking in and enrolling |
| `health.read` | Reading answers about health and opening private files. A key gets it only from someone who may do everything |
| `imports.run` | Checking and running imports |
| `imports.deliver` | Handing over the files of one system. Harbor makes such a key itself |
| `export.read` | Exporting lists. Together with `settings.manage`, both at every club, taking all data out. A key takes all data out with this one alone |
| `audit.read` | Reading the audit log |
| `reports.read` | Reading reports, which count whole clubs, beside the permission for what they count: `memberships.read` or `schedule.read`. Rows about members also take `people.read`. The hours of coaches take this or `schedule.write` |
| `staff.manage` | Inviting staff and giving roles, never more than one holds |
| `settings.manage` | Sign-in providers, keys, websites and apps, session times, updates and how a club bills |

The `type` of an error says when a session needs something: `signed_out`, `locked` after a time without use, `checking` while the directory is asked, `no_role`, `directory_needed` when a role counts only after a sign in with the company directory, `emergency` for what the emergency administrator cannot do, and `prove_again` for the most serious actions.

Inviting staff, roles, providers and keys take a person. So do approving, starting or resuming a billing run, approving a write off, changing the payment provider or who shares a bill, and giving back more than the club's limit, and those need a sign in from the last ten minutes. A key is refused there with `403`, whatever it was given.

A key stands for a program, so it does nothing a member or a colleague has to answer for. Selling a membership, every change to one, undoing one and raising prices take a signed in person. So do setting the price of a program and giving a place in a program with a price, also a free one. So does charging a card or bank account on file, a debt or a card reader, paying with a gift card, choosing which payment method is charged, installments, refunds, credit, credit notes, billing or waiving a fee, clearing the mark on a payment, keeping money that came twice as credit, merging two people, changing an agreement with a company, taking somebody off its list, and the billing settings of a club. The refusal comes before anything is written. Previews are open to a key with `memberships.read`.

Changing the payer of a membership takes a sign in from the last ten minutes, now or for a later day, as a change of its own or because the membership goes to somebody else. So does taking such a change back, writing down an agreement with a company, and making one last longer or cover more memberships of family.

Where Harbor charges an account by itself, a bill is as good as a charge. So a key makes one only for an account that is billed by invoice, also for a gift card. It makes no gift card for an account with credit, since the credit would pay for it, brings no promise to pay forward on an account that is charged automatically, and agrees to no bank debit. Each is refused with `403`.

With `billing.write` a key sends bills to accounts that are billed by invoice, works out runs and records cash, checks and wires. `memberships.write`, `billing.refund`, `schedule.own` and `schedule.away` are given to no key, because nothing they open is for one. A key that can change something has a last day, at most one year away. What a key does is in the audit log with its name and `made_by`, the person who made it.

At the desk a key reads, counts the stock and writes down deliveries. Selling, taking money, giving it back, the drawer, prices, and who comes in take a person.

A machine beside a desk or a door has its own key, and reads codes with it. It can open only `/v1/machine`, for its own club, until it is switched off.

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
- The kind of `actor` is `provider` when a payment provider reported what happened, and `harbor` when Harbor did it by itself. Neither has an id. The audit log has the name of the provider.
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
| `membership.exception_waits`, `membership.exception_answered` | A change that goes far against the rules was asked for, and a second person said yes or no. Until then nothing about the membership changes |
| `membership.state_changed` | From and to `pending`, `active`, `frozen` or `ended`, with the day |
| `membership.month_billed`, `membership.month_not_billed` | A month that no run bills any more was billed by hand, with the `invoice_ids`, or somebody decided not to bill it |
| `membership.days_in_question` | Files of another system call days paid that Harbor has not billed, or has billed too. `data` has the last of these days, `to` |
| `membership.days_not_paid`, `membership.days_paid_elsewhere` | Somebody answered: Harbor is right, or the files are |
| `price_increase.committed`, `price_increase.dropped` | A price increase was decided |
| `person.merged` | Two records became one. `data` has `kept_id` and `gone_id`, and the API goes on answering to both. A place or an enrollment that both had is there once afterwards: the other is told as `booking.cancelled` or `enrolment.cancelled` with the `kept_id` of the one that stays, so nobody has to hear that a class was cancelled |
| `person.blocked`, `person.unblocked`, `household.changed`, `relationship.changed`, `company.added`, `company.changed` | As they say |

A reader that keeps its own copy of members needs `person.merged`.

### Events about migration

| Event | Written when |
| --- | --- |
| `import.held`, `import.late` | A delivery looks odd and waits for a person, or none was loaded in twice the expected time. The second is written once for each silence, and `why` says `none_came`, `not_checked` when one came whose check or load did not come to its end, or `waits` for a person |
| `move.started`, `move.closed` | A club's move begins and ends |
| `move.gate_passed_over` | A club may switch without one of the five gates |
| `move.billing_compared` | A month was compared |
| `move.switched`, `move.rehearsed`, `move.returned` | Harbor runs a club, some people or some classes, practised it, or gave them back |
| `move.stands_still` | A switch or a way back was cut off three times, and a person has to go on with it |
| `move.off_billing_confirmed` | Somebody let Harbor charge these payers, after the old system stopped and a later import agreed. Harbor may charge from here |

### Events about the schedule

An event with `tell` set to false sends no message: whoever did it chose to tell nobody. It is written, logged and handed to webhooks all the same. Without the field the messages go as they are switched on.

| Event | Written when |
| --- | --- |
| `session.created`, `session.published`, `session.changed`, `session.cancelled` | A session is planned, opened, moved or called off. When coaches are told of a new time or room, or that it is cancelled, `tells` has them, and `was` where it stood before |
| `booking.made`, `booking.waiting`, `booking.promoted`, `booking.cancelled` | Somebody has a place, waits, moves up, or gives it back. A session that is called off writes one `booking.cancelled` for each person |
| `session.covered` | A session was given to somebody else. With `instructor_id`, and `instead_of` for whoever could not teach it. Without `instructor_id` they were taken off and nobody new was put on. `took_it` says that the coach took it by themselves. Those settled at once share `part_of` |
| `cover.settled` | Several classes got another coach, moved or were cancelled together, in one request or in several parts, and the last part is through. `part_of` is the one of their events, `count` how many. A change to a whole weekly pattern is a set too, and has its `pattern_id`, and a program that is cancelled has its `offering_id`. Tell coaches from this one, not from each class. When a page is closed halfway it comes 5 minutes after the newest part |
| `booking.session_changed` | The time, room or coach changed for someone booked or on the waitlist. One for each person, with what changed, where the class was before (of a class that had moved already, only the start they booked), whether they are waiting and whether the class has a coach |
| `booking.several_changed` | Several classes were changed or cancelled at once, such as a whole weekly class. One for each person, after the `booking.session_changed` and `booking.cancelled` it lists in `events`. Those have the same `together`. Write to the person from this one, not from each class |
| `booking.attended`, `booking.missed` | Somebody came or did not |
| `booking.fee_waived` | The fee for a late cancel or a no show was let go. With `credit_note_id` when it was billed already |
| `enrolment.made`, `enrolment.waiting`, `enrolment.promoted`, `enrolment.cancelled` | The same for a program |
| `cover.asked`, `cover.taken`, `cover.withdrawn` | A session is offered to those who can take it, and who took it. With `offered_to` in the first and `instructor_id` in the second |
| Any of these with `"tell": false` | Whoever did it chose to tell nobody. It happened all the same, but do not send a message about it |
| `instructor.qualification_expiring` | A qualification runs out soon. Written once |
| `rental.asked`, `rental.answered` | Somebody asks for a room, and gets an answer |

### Messages

Every message Harbor can send is a **kind**, such as `booking_made`. `GET /v1/message-kinds` lists all of them, on or off, with the event that sets each one off. Where no part of Harbor writes that event, `missing` says so, and the kind cannot be switched on.

- **A club sends nothing until it begins.** `sends_from` in `/v1/message-rules` is the moment it began. What happened before sets nothing off, and an import sets nothing off either.
- **One event makes one message** for each kind, person and way, also after a restart. Before it leaves, Harbor asks again whether it is still true, still wanted and still allowed. A reminder for a class that moved is not sent.
- **Texts** are blocks: `text`, `button`, `details` and `address`. Words to fill in stand in double curly brackets. Every value is escaped and no HTML is accepted. A button names a page, such as `pay`, and never an address. A text with a word nobody knows, or without something its kind must say, cannot be published.
- **News** needs a yes, and carries the two headers of RFC 8058, so that a mailbox can stop it with one press. A text message needs a yes too. Everything else by email is about what somebody has, and goes unless they said no.
- **Some days ahead**, Harbor writes an event of its own: `membership.freeze_ends_soon`, `membership.commitment_ends_soon`, `membership.price_changes_soon`, `booking.starts_soon`, `enrolment.starts_soon`, `payment_method.ends_soon`, `document.runs_out_soon` and `sign_link.waiting`. On the day itself it writes `person.birthday`, for adults with a membership and once a club switched that message on. Webhooks can listen to these as well.

A program of your own that sends messages tells Harbor what came back with `POST /v1/message-adapters/{id}/word`: `came_back`, `complained`, `stop`, `start` or `help`. The body is signed with the secret of that way out, in the same form as a webhook.

### Texts that begin on a day

A paper is published with `POST /v1/document-templates/{id}/publish` and a message with `POST /v1/message-kinds/{kind}/publish`. Both take `starts_on`, and without it the text counts at once.

- **A day begins at midnight by the clock of each club.** So one text can be in use at one club while another club still has the one before.
- **It has to be a day that has come nowhere yet.** Until it has come at the first club, `call-off` takes it back. After that somebody may have signed or received it.
- **Nothing is passed over.** While a text waits, one that would begin sooner is refused with `409`.
- **Whoever is signing keeps the text the page was made with.** `newer_since` on that paper says since when the club has a newer one.

With `second_person` in `/v1/document-approval`, a paper is published only after somebody who wrote none of it has approved exactly those words with `answer`. The database refuses it as well. A key cannot approve, and switching the rule off takes a person who signed in within the last ten minutes.

| Event | Written when |
| --- | --- |
| `template.published`, `template.called_off` | A text of a paper was published, or taken back before its day |
| `template.approval_asked`, `template.approved`, `template.sent_back` | Somebody asked for a second person, and got an answer |
| `paper_approval.changed` | The rule for a second person was switched on or off |
| `message_text.published`, `message_text.called_off` | The same for the text of a message |

### Webhooks

Each delivery is a `POST` of the event as JSON. An answer in the 200s within ten seconds counts as delivered. Anything else is tried again after 1, 5 and 30 minutes and 2, 6, 12 and 24 hours, and then given up. Staff can see every try and send any delivery again.

The header `Harbor-Signature` looks like `t=1893456000,v1=5257a8...`. To check it, take HMAC SHA-256 of the time, a dot and the exact body with your secret, compare it with each `v1` and refuse a time more than five minutes from now. After a secret is changed, both the old and the new one sign for 24 hours, so there are two `v1`.

Addresses must use https and be on the public internet. Harbor checks the address again each time it connects and does not follow redirects, so a name cannot be pointed at a private network later. On your own machine, `harbor serve --allow-private-webhooks` turns that off.
