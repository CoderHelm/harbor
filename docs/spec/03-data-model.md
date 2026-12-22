# 3. Data model

## Conventions

- One PostgreSQL schema per module.
- Ids are `uuid` version 7. Times are `timestamptz` in UTC. A business date, such as a billing date, is a `date` in the club's time zone.
- Money is `amount_minor bigint` with `currency char(3)`.
- A record that can change has `version int`, raised on each change. The API returns it as the `ETag` and expects it back in `If-Match`.
- Rows are not deleted. A record that stops applying gets an end date or a closed state. Erasing a person on request is the one planned exception, covered on the [security page](07-security.md).
- A list of allowed values is a `CHECK`. A list the club can extend is a table.
- No key from another system is ever a primary key.

## Tables

Tables marked **built** exist today. The others are the agreed shape for work on the [roadmap](08-roadmap.md) and may gain detail when they are built.

### People

| Table | One row is | |
| --- | --- | --- |
| `person` | A human being, for life | built |
| `person_contact` | An email, a phone or an address | built |
| `person_external_ref` | A person's key in another system | built |
| `household`, `household_member` | People who share a home, and each person in it | built |
| `relationship_kind`, `relationship` | A kind of tie, and one person's standing toward another with its rights | built |
| `person_note` | A note staff wrote | built |
| `login_identity`, `login_invite` | A member's login, and an invitation to take over a profile | |
| `company`, `company_agreement`, `company_member` | A company, what it agreed to pay, who it covers | |
| `person_field`, `person_field_value` | A field the club adds, and its values | |
| `consent`, `block` | A yes or no to contact, and a stop on entering, booking, buying or signing in | |

Rights start as `book_for`, `pay_for`, `view`, `sign_for` and `pick_up`.

### Catalog

| Table | One row is | |
| --- | --- | --- |
| `plan` | A membership plan and its terms | built |
| `kind` | A kind of record, such as a plan, a price or a page, with its fields. A new kind is a row and needs no new screen | built |
| `item` | One record of a kind, for life | built |
| `draft` | What is being written about a record. At most one, with everybody who wrote part of it | built |
| `approval` | A second person's answer, with a copy of exactly what they looked at | built |
| `version` | How the record stood from a date on, with who wrote, approved and published it. Never edited | built |
| `called_off`, `due` | A version stopped before its day, and a version whose day has not come at a club | built |
| `release` | Drafts that go out together | built |
| `image` | An image, what it shows, and its web sizes | built |

The kinds that come with Harbor are plans, session packs, services, fees, retail items, prices, offers, entitlements, freeze, cancellation, unpaid balance and booking policies, account mappings, documents, forms, document requirements, messages, club details, pages and news. [Content](09-content.md) says how they are changed.

A plan has the same id in `item` and in `plan`. `plan` is the copy that memberships, imports and exports read. Publishing a plan writes it, and an import that writes it adds a version.

### Memberships

| Table | One row is | |
| --- | --- | --- |
| `membership` | A plan held by a payer at a club | built |
| `membership_person` | A person it covers | built |
| `membership_price_line` | One part of what it costs, with a reason | built |
| `membership_freeze` | A freeze and its dates | built |
| `membership_addon`, `membership_change` | An extra, and a dated change | |
| `entitlement_grant`, `entitlement_usage` | What a person may use, and each use | |

### Billing

| Table | One row is | |
| --- | --- | --- |
| `account` | Who pays, at which club | built |
| `payment_method` | A stored way to pay: the provider's reference and never a card number | built |
| `ledger_account`, `ledger_entry` | The chart of accounts, and one line of a balanced transaction | built |
| `invoice`, `invoice_line`, `payment`, `payment_allocation`, `refund`, `dispute` | Bills and the money against them | |
| `billing_run`, `billing_run_item` | A monthly run, and one membership in it | |
| `order`, `order_line`, `gift_card`, `installment_plan`, `installment` | Sales and ways of paying over time | |
| `debt_case`, `debt_step` | An unpaid balance and each step taken | |
| `tax_rate`, `terminal`, `drawer_count`, `bank_deposit`, `stock_item`, `stock_movement` | The front desk and finance | |

### Bookings

`activity_group`, `activity`, `resource`, `season`, `offering`, `offering_part`, `session_series`, `session`, `enrollment`, `booking`, `waitlist_entry`, `instructor`, `qualification`, `instructor_availability`, `session_staff`, `level`, `person_level`, `team`, `team_member`, `resource_hold`. None are built yet.

A weekly pattern (`session_series`) makes dated sessions. A course, a camp or a league season is an `offering` that people enroll in. A room held for upkeep is a `resource_hold`, so nobody needs to invent a fake class to block a room.

### Access and documents

`desk`, `door`, `machine`, `entry_credential`, `entry`, `allow_list_version`, `file`, `document`, `signature`, `form_answer`, `message_log`. None are built yet.

### Platform

| Table | One row is | |
| --- | --- | --- |
| `club` | A location, with its time zone and currency | built |
| `staff_user`, `staff_session`, `sign_in_link` | A staff member, a signed in browser, a link that works once | built |
| `api_key` | A key a system calls with, stored as a hash | built |
| `audit_log` | Who did what, with before and after | built |
| `outbox_event` | An event, saved with its change | built |
| `request_key` | A change request already seen, with its answer | built |
| `import_batch`, `import_file`, `import_record`, `import_problem` | A load, its files, what each row became, and each refused row | built |
| `legal_entity`, `role`, `role_grant`, `setting`, `webhook_subscription`, `webhook_delivery` | The rest of running an organization | |

## What the database itself refuses

These hold even if the program has a bug.

- Changing or deleting a ledger line or an audit entry.
- Committing a ledger transaction whose lines do not sum to zero in each currency.
- A negative or zero length range of dates.
- Two primary emails for one person, or one person twice in the same household at once.
- A person related to themselves.
- A price override or a free membership without a reason.
- The same row from the same old system loaded as two records.
- Changing or deleting a published version or an approval.
- Publishing a price, an offer, a policy, a plan or a legal document that nobody approved, that its writer approved, or that is not word for word what was approved.

Triggers hold what a constraint cannot: that the ledger, the audit log, versions and approvals are only added to, that a ledger transaction balances, that a version was approved, and that a plan an import wrote becomes a version. A role with fewer grants would do part of the same job, but only for clubs that set one up.
