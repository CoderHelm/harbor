# 3. Data model

## Conventions

- One PostgreSQL schema per module.
- Ids are `uuid` version 7. Times are `timestamptz` in UTC. A business date, such as a billing date, is a `date` in the club's time zone. What is about no club in particular goes by the earliest day at any of them.
- Money is `amount_minor bigint` with `currency char(3)`.
- A record that can change has `version int`, raised on each change. The API returns it as the `ETag` and expects it back in `If-Match`.
- Rows are not deleted. A record that stops applying gets an end date or a closed state. 
- A list of allowed values is a `CHECK`. A list the club can extend is a table.
- No key from another system is ever a primary key.

## Tables

Tables marked **built** exist. The others are the agreed shape for whoever builds that part.

### People

| Table | One row is | |
| --- | --- | --- |
| `person` | A human being, for life | built |
| `person_contact` | An email, a phone or an address | built |
| `person_external_ref` | A person's key in another system | built |
| `household`, `household_member` | People who share a home, and each person in it | built |
| `relationship_kind`, `relationship` | A kind of tie, and one person's standing toward another with its rights | built |
| `person_note` | A note staff wrote | built |
| `person_merge` | Two records of one person made one: both as they were, what was chosen, who did it and why | built |
| `company`, `company_agreement`, `company_employee` | A company and where its bills go, what it agreed to pay, and a person on its list | built |
| `person_field`, `person_field_value` | A field the club adds, and its values | |
| `person_photo` | The photo the front desk sees | built |
| `photo_refusal` | Somebody does not want a photo of them, or a parent does not want one of a child | built |
| `block` | A stop on entering, booking, buying or signing in, with a reason and an end | built |

Rights start as `book_for`, `pay_for`, `view`, `sign_for` and `pick_up`.

### Members on other sites

Kept in the schema `members`. See [developers](11-developers.md).

| Table | One row is | |
| --- | --- | --- |
| `app` | A website or phone app the club lets in, with its publishable key and allowed origins | built |
| `attempt` | One visit to the sign-in page | built |
| `session`, `token` | A member signed in through one app, and its tokens, stored as hashes | built |
| `rate` | How often somebody called in one minute or hour | built |

### Catalog

| Table | One row is | |
| --- | --- | --- |
| `plan` | A membership plan and its terms | built |
| `kind` | A kind of record, such as a plan, a price or a form, with its fields. A new kind is a row and needs no new screen | built |
| `item` | One record of a kind, for life | built |
| `draft` | What is being written about a record. At most one, with everybody who wrote part of it | built |
| `approval` | A second person's answer, with a copy of exactly what they looked at | built |
| `version` | How the record stood from a date on, with who wrote, approved and published it. Never edited | built |
| `called_off`, `due` | A version stopped before its day, and a version whose day has not come at a club | built |
| `release` | Drafts that go out together | built |
| `image` | An image, what it shows, and its web sizes | built |
| `website_record` | Pages and news from before, each with its draft and its versions. Harbor only keeps them, and no screen shows them | built |

The kinds that come with Harbor are plans, session packs, services, retail items, prices, offers, entitlements, kinds of freeze, the rules for a freeze, for leaving, for changing plan and for exceptions, reasons and club details. Others, for documents, forms, who signs what, messages, unpaid balances, bookings, accounts and fees, are marked as ended: what was written stays to be read, and nothing is added. [Content](15-content.md) says how they are changed.

A plan has the same id in `item` and in `plan`. `plan` is the copy that memberships, imports and exports read. Publishing a plan writes it, and an import that writes it adds a version.

### Memberships

| Table | One row is | |
| --- | --- | --- |
| `membership` | A plan held by a payer at a club | built |
| `membership_person` | A person it covers | built |
| `membership_price_line` | One part of what it costs, with a reason | built |
| `membership_freeze` | A freeze and its dates | built |
| `membership_addon` | An extra with its own price and dates | built |
| `membership_share` | The part of a membership a company pays | built |
| `endless_freeze` | A view: a membership that is frozen now with nothing that says until when, so nobody pays for the plan | built |
| `brought_price` | A price with dates that was set before the membership was moved in | built |
| `membership_start`, `membership_change` | How a membership stood at first, and each dated change since | built |
| `freeze_kind`, `price_reason` | The kinds of freeze and the reasons for a price a club uses | built |
| `reason` | Why somebody leaves or freezes, chosen from a list. Kept in step with the published records | built |
| `policy` | What the terms allowed before the published rules were followed. No longer read | kept |
| `price_increase`, `price_increase_item` | A new price for everyone on a plan, and one membership in it | built |
| `entitlement_grant`, `entitlement_usage` | What a person may use, and each use | |

**How changes work.** A change is a record with a day, a reason and who made it, and it is never edited. What a membership is on any day is worked out from how it started and the changes since, in the order of their days. The tables above it, such as `membership_freeze`, hold what that gives for today, so that lists are quick to read. An undone change stays on record and is left out of the sum. A change that does not fit with the others is refused with the reason. A job in every hour brings each membership to today in its club's time zone. It does one membership in one transaction, so it can stop anywhere, and it makes up for days it missed in their order.

A membership that was moved in and never changed in Harbor has no start of its own yet. The rows from the files say how it stands and what is ahead, and a later file may still correct them. The first change made in Harbor keeps how it stood, and from then on a file no longer touches it.

**What is owed.** `memberships::due` says what each live membership owes for the periods that begin in given dates, line by line: the price and its reason, frozen and free days, extras, the company's part, and anything owed once. Part of a period is counted by the day in whole cents, and the parts always add up to the whole. A billing run leaves out what was billed already, see [Billing](10-billing.md).

### Billing

| Table | One row is | |
| --- | --- | --- |
| `account` | Who pays, at which club | built |
| `payment_method` | A stored way to pay: the provider's reference and never a card number | built |
| `ledger_account`, `ledger_entry` | The chart of accounts, and one line of a balanced transaction | built |
| `ledger_txn` | What a transaction is for. One thing is posted once | built |
| `club_settings`, `club_ledger`, `tax_category`, `tax_rate`, `accounting_map` | What a club decides about its billing | built |
| `split` | A part of a membership another person pays, or a fixed amount from anybody | built |
| `invoice`, `invoice_line`, `invoice_tax`, `settlement` | A bill or credit note, and what was put against it. `invoice.written_off_minor` is the sum of its write offs, kept so that they are found quickly | built |
| `payment`, `refund`, `dispute` | Money taken, given back and argued about | built |
| `billed_days` | Days a membership or one of its extras was billed for, by Harbor or by the system before it | built |
| `run`, `run_item`, `comparison` | A monthly run, one payer in it, and a run held against another system's file | built |
| `installment_plan`, `installment`, `gift_card`, `gift_card_move` | Ways of paying over time and ahead | built |
| `price`, `place`, `place_end` | What a program costs, each place as it was sold with its bill, and what was decided about the bill of a place that ended | built |
| `debt_step`, `debt_case`, `debt_step_done`, `write_off` | A club's steps, an unpaid balance, each step taken, and a debt given up | built |
| `payment_failure`, `unread` | Why a payment did not work or came back, and what follows, and the payments whose failure has not been read yet | built |
| `method_link` | A link with which a payer stores a way to pay, or pays what is due | built |
| `agreement` | What a payer agreed to before a way to pay was stored, in the words they saw. It never changes | built |
| `provider_account`, `provider_ask`, `provider_notice`, `provider_look`, `method_setup` | A payment provider, what it was asked, what it sent, how far its own list was read, and a page to store a card | built |
| `payout`, `payout_line`, `deposit`, `deposit_payment` | What reached the bank | built |
| `payout_report`, `shared_payout`, `shared_line`, `shared_fee` | How far a report was read, and a payout that several clubs share: the whole, the lines of no club yet, and where a kind of fee goes | built |

### Bookings

| Table | One row is | |
| --- | --- | --- |
| `activity_group`, `activity_kind`, `activity` | A part of the schedule, a kind of activity, and what is offered, described once for all clubs | built |
| `activity_club` | Only what one club does differently: length, places, waitlist, booking rule, or not offered there | built |
| `space_kind`, `space`, `spot` | A room, court, rink or pool, and a bike or mat in it | built |
| `booking_rule` | When booking opens and closes, until when it can be cancelled, what a late cancellation or a missed session costs, when the waitlist stops moving | built |
| `pattern`, `pattern_staff`, `pattern_gap` | A weekly pattern, who teaches it, and a date it could not fill with the reason | built |
| `session`, `session_staff` | One date with its time, room and places, how many came, did not come or cancelled late, and who leads, assists or covers it with the pay agreed that day | built |
| `hold_kind`, `space_hold`, `rental_request` | A room kept for upkeep, own use or a rental, and somebody asking to rent one | built |
| `booking` | One person's place or wait in one session, how it is covered, and whether they came | built |
| `pack`, `document_on_file` | Sessions paid for ahead, a paper handed in. These stand in until the catalog and documents modules own them | built |
| `entitlement` | What every plan lets a person book. Coaching is on the plan itself | built |
| `instructor`, `instructor_club`, `instructor_hours`, `instructor_away` | Who teaches, at which clubs, when they can be booked and when they are away | built |
| `qualification_kind`, `instructor_qualification` | A qualification, and who holds it at which level, for which club and until when | built |
| `pay_rate`, `cover_request` | A dated rate, and a session offered to those who can take it | built |
| `season_kind`, `season`, `offering`, `offering_part` | A term, camp or league season, what people enroll in, and a week or a choice inside it | built |
| `enrolment`, `enrolment_part` | One person in one offering, and the parts chosen | built |
| `offer` | A free place that is kept for somebody on the waitlist, when they were told, and how it ended | built |
| `level`, `person_level` | A level in a group, and who passed it, when and with which coach | built |
| `external_ref` | The id a pattern, session, booking, room, coach or blocked time has in another system | built |
| `team`, `team_member` | A team, and a player who is invited, plays or left | built |

A weekly pattern makes dated sessions a set number of weeks ahead and keeps doing so. It holds the time on the wall, so a class at 18:00 stays at 18:00 when the clocks change. A date it cannot fill is kept as a gap with the reason and tried again.

A club that is moving can keep its classes in its old system for a while and have them copied here. A copy is found again by its outside id, so sending it twice changes nothing. Nobody is told and nothing is charged. A copied pattern has `makes` off: Harbor makes no sessions from it and staff cannot change them. Turning it on is the moment Harbor takes over, and the pattern carries on after the last copied session. The functions for this are in `schedule/outside.rs`.

A course, a camp or a league season is an `offering` that people enroll in. An enrollment gives a place in each of its sessions. A program with a price in `billing.price` gives no place without a row in `billing.place`, which holds what was sold, to whom, and the bill. When a billed place ends, `billing.place_end` waits for a decision, and until then the database takes no automatic charge for that bill. Nobody moves up from the waitlist of such a program by itself. A free place is an `offer` to the next in line who may still join, counts as taken for everybody else, and is kept for 24 hours from the moment the message about it was handed on, or until the program starts. With less than two hours to the start nothing is offered, and the desk decides. A room held for upkeep is a `space_hold`, so nobody needs to invent a fake class to block a room.

### Access

| Table | One row is | |
| --- | --- | --- |
| `club_rule`, `plan_access` | What a club chose about coming in, and where and when a plan opens the door | built |
| `signing_key` | The key that signs entry codes and allow lists | built |
| `card_system`, `entry_credential` | Where cards come from, and one person's card or barcode | built |
| `point`, `machine_kind`, `machine` | A desk or a door, and a computer beside it with its own key | built |
| `entry`, `entry_undone`, `guest_pass` | Someone came in or was not checked in, that this was a mistake, and a guest of a member | built |

### Desk

| Table | One row is | |
| --- | --- | --- |
| `item`, `item_barcode`, `item_club` | Something sold at a desk, its barcodes, and its price and count at a club | built |
| `item_rate` | What every member, or the members of one plan, pay for an item at a club | built |
| `stock_movement` | Why a count changed: a sale, a return, a delivery, a recount, a transfer, an adjustment or a write off | built |
| `sale`, `sale_line`, `sale_payment` | A sale or a return, what was in it and how it was paid | built |
| `balance_payment` | The payment that money toward a balance became | built |
| `drawer_refund` | Cash given back for a payment, and the drawer it came out of | built |
| `deposit_part` | A counted drawer, or a check or wire from a sale, and the deposit it went into | built |
| `club_pay_method`, `drawer` | How a club lets people pay, and a cash drawer from opening to its count | built |

### Documents

| Table | One row is | |
| --- | --- | --- |
| `template`, `template_version` | A text people sign or receive, and one version of it, fixed once published, with the day it begins | built |
| `text_rule`, `text_approval` | Whether a second person approves a text before it is published, and each answer with exactly the words it was given to | built |
| `requirement`, `letter_rule` | Who must sign what and how often, and which letter an event writes | built |
| `sign_link`, `link_item` | A link that lets one person sign, once, what it covers and how it was handed over | built |
| `document`, `answer`, `attachment` | A signed copy or a letter, an answer to one of its questions, and a file staff added | built |
| `club_rule`, `right_proof` | How a club lets people sign, and how staff know that somebody may sign for a child | built |
| `withdrawal` | Why a signed paper no longer counts, and since when | built |
| `keep_rule`, `hold`, `forget_request` | How long each kind is kept, what stops deleting for a claim, and who asked for papers to be deleted and who agreed | built |

### Messages

| Table | One row is | |
| --- | --- | --- |
| `adapter`, `sender_check` | How messages leave, and what the domain of a sender said about SPF, DKIM and DMARC | built |
| `setup`, `club_rule` | Where buttons lead, and for each club when it began to send, its address, quiet hours and limit for a day | built |
| `kind_rule`, `own_kind` | What was chosen for a kind of message, and the kinds a club made for events of its choice | built |
| `text_version` | A draft or a published text of a kind, by club and language, with the day it begins. A published one is never edited | built |
| `text_called_off` | A published text that was called off before its day. Papers have the same table | built |
| `reminded` | One thing that came up and was written about, so that it is written about once | built |
| `address_stop` | An address nothing is sent to any more, and why | built |
| `stop_link` | The code behind a link that stops news, as a hash | built |
| `person_language` | The language somebody is written to in | built |
| `consent` | A yes or no from one person for one channel | built |
| `message` | One message to one person, and what became of it | built |

### Platform

| Table | One row is | |
| --- | --- | --- |
| `club` | A location, with its time zone and currency | built |
| `staff_user`, `staff_session`, `sign_in_link` | A staff member, a signed in browser, a link that works once | built |
| `api_key` | A key a system calls with, stored as a hash | built |
| `audit_log` | Who did what, with before and after | built |
| `audit_seal` | A fingerprint over each stretch of the audit log and the seal before it | built |
| `outbox_event` | An event, saved with its change | built |
| `request_key` | A change request already seen, with its answer | built |
| `report_day`, `report_day_split`, `report_day_changed` | What a report counted at a club on a day that is over, the classes of all clubs by class and by hour, and the days that changed since and are counted again within the hour | built |
| `import_batch`, `import_file`, `import_record`, `import_problem` | A load, its files, what each row became, and each refused row | built |
| `webhook_endpoint`, `webhook_delivery`, `webhook_try` | An address that is told about events, one event for it, and each time it was sent | built |
| `run_by`, `person_here` | Who runs one kind of data at a club, and a member who moved before the club. The only record of who may charge | built |
| `move`, `move_turn` | A club's move, and each time Harbor took something over or gave it back | built |
| `move_ask`, `move_reason`, `move_look`, `move_proof`, `move_staff`, `move_pass`, `move_line`, `move_day` | What is asked for, reasons with a name, members compared by eye, billing compared, desk staff, gates passed over, the run sheet, and the daily checks | built |
| `feed` | A system Harbor follows, how often it delivers and what makes a delivery odd | built |
| `move_change`, `incoming_change` | A change made in Harbor that the old system has to get, and one from the old system that was not applied | built |
| `move_membership` | How a membership stood with its changes when it was given back. Its files count again from there. `membership.given_back_at` is that moment. What Harbor billed before it keeps its payer, its price and its parts, and is never corrected | built |
| `legal_entity`, `role`, `role_grant`, `setting` | The rest of running an organization | |

## What the database itself refuses

These hold even if the program has a bug.

- Changing or deleting a ledger line or an audit entry.
- Committing a ledger transaction whose lines do not sum to zero in each currency.
- A negative or zero length range of dates.
- Two primary emails for one person, or one person twice in the same household at once.
- A person related to themselves.
- A price override or a free membership without a reason.
- Two prices, two freezes, or one person twice, on one membership on the same day.
- Changing what a membership change says, or removing one.
- One price increase reaching a membership twice.
- The same row from the same old system loaded as two records.
- Changing a signed copy, or deleting one before its time.
- Changing or deleting an entry, a sale, a stock movement, a yes or no to messages, or a published template. Only when two records of one person become one do they follow to the record that is kept, and a no on either record stays a no. While the papers of one of them are being deleted, the two cannot be made one.
- A return of more than was sold.
- The same entry from a machine, or the same message for one event and person, twice.
- Changing or deleting a published version or an approval.
- Publishing a price, an offer, a policy, a plan or a legal document that nobody approved, that its writer approved, or that is not word for word what was approved.
- A change in Harbor to something the old system runs, and a change by an import to something Harbor runs.
- A charge or a bill for a payer before somebody confirmed that the old system stopped billing them.
- Billing any day of a membership twice, also one another system billed, or a gap in the invoice numbers of a club.
- An invoice that does not add up, or one settled for more than it comes to.
- Giving back more than was taken, or spending more credit than there is.
- Two charges on their way for the same payer.
- Two things in one room at one time, counting the minutes kept free after a session.
- An instructor in two places at one time, at any club, or teaching while away.
- One place, one waitlist place or one spot more than there is.
- A person booked twice into one session.
- Taking more sessions from a pack than it holds.
- A cancelled session without a reason.

Triggers hold what a constraint cannot: that the ledger, the audit log, the history of changes, versions and approvals are only added to, that a ledger transaction balances and the other rules about more than one row of money hold, that a version was approved, and that a plan an import wrote becomes a version. They are there because a role with fewer grants would do part of the same job, but only for clubs that set one up. In the bookings schema triggers keep two things true: the count of places taken, and the list of times a room or an instructor is in use. An exclusion constraint on that list is what refuses an overlap. There are no other triggers.
