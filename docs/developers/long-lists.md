---
menu: Long lists
description: Ask for the rows you need from a list of thousands, in the order you want, and find one name while somebody types.
order: 35
also: filter search sort pagination cursor page picker typeahead autocomplete scope club where total count saved view export csv job
---

# Long lists

A list with `/page` in its address takes the same questions, whatever is in it.

| List | Address |
| --- | --- |
| Members | `/v1/people/page` |
| Who owes | `/v1/unpaid/page` |
| Products, prices and rules | `/v1/content/page` |
| Rules for freezes, leaving, changing plan and exceptions | `/v1/rules/page` |
| What everything costs | `/v1/prices/page` |
| Club hours | `/v1/club-hours/page` |
| Staff | `/v1/staff/page` |
| Coaches | `/v1/instructors/page` |
| Clubs | `/v1/clubs/page` |
| Companies | `/v1/companies/page` |
| Planned changes of memberships | `/v1/membership-changes/page` |
| Price increases | `/v1/price-increases/page` |
| Invoices and credit notes | `/v1/invoices/page` |
| Payments | `/v1/payments/page` |
| Billing of each club | `/v1/billing/clubs/page` |

| Parameter | What it does | Example |
| --- | --- | --- |
| `scope` | Only what belongs to one `club:`, [`region:`](regions.md) or `set:` of clubs | `scope=club:0190a000-0000-7000-8000-000000000001` |
| `search` | Rows that hold every word | `search=ada moss` |
| `where` | One condition. Send it again for more, and all have to hold | `where=status:any:active,invited` |
| `sort` | One field or two. `-` turns the order round | `sort=-last_seen,name` |
| `limit` | Rows on a page, 50 without it and 200 at most | `limit=100` |

[Fields](#fields) has what each list can be asked for. A field that a list does not have is answered with `422`, and the answer names the ones it has.

## Write a condition

A condition is a field, an operator and a value, with `:` between them.

| Operator | For | Value |
| --- | --- | --- |
| `any`, `none` | Ids and words | One or more, with commas. A comma inside a value is `%2C` |
| `is` | Yes or no | `yes` or `no` |
| `empty` | Fields that can have no value | `yes` or `no` |
| `over`, `under` | Numbers and amounts | A whole number. An amount is in cents, or the smallest unit of its currency |
| `from`, `to` | Days. Both days are included | `2030-01-31` |

`where=id:any:` with ids works on every list.

### Amounts

Amounts are compared in one currency. Where you look at clubs with several, add `where=currency:any:USD`. Without it the answer is `422` and names the currencies.

Sorted by an amount, the rows of one currency stand together: with `sort=-owes` first those in the currency most clubs use, then those in the next. Someone who owes in several currencies counts with the one most clubs use.

## Fields

A field in bold can also be used in `sort`.

### Members

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by |
| **`number`** | `empty`: the number they had in an earlier system |
| `status` | `any`, `none`: `active`, `leaving` in the next 30 days, `frozen`, `starts` later, `ended`, `none` |
| `plan_id` | `any`, `none`: a membership that has not ended |
| `club_id`, `region_id` | `any`, `none`: the home club, or the region it is in |
| `company_id` | `any`, `none`, `empty` |
| **`owes`** | `over`, `under`, `empty`: owed at the clubs you look at. It needs the permission `billing.read` |
| `way_to_pay` | `any`, `none`: `card`, `bank`, `invoice`, `none`. It needs the permission `billing.read` |
| `needs` | `any`, `none`, `empty`: `guardian`, `nobody_covered`, `no_end`, `up_to_date`, and with the permission `billing.read` also `way_to_pay` |
| **`joined`** | `from`, `to`, `empty` |
| **`age`** | `over`, `under`, `empty` |

`scope` takes everybody who has something to do with the club: at home there, with an account or with a membership. `owes_minor` is `null` where you may not read the bills of a club.

### Who owes

One row for each person and each company that owes. `kind` says which it is. A company has a name, the email of its contact and what is said about the debt, and nothing that only a person has. `scope` asks where the money is owed. The list has the fields of the members, and these.

| Field | Operators |
| --- | --- |
| **`kind`** | `any`, `none`: `person`, `company` |
| **`club_id`** | `any`, `none`: where a person is at home, or where a company owes |
| **`late_days`** | `over`, `under`: days since the oldest open part was due |
| **`why`** | `any`, `none`, `empty`: `no_method`, `closed`, `expired`, `funds`, `declined`, `invoice` |
| **`tries`** | `over`, `under`: how often a card or bank account was tried |
| **`told_on`** | `from`, `to`, `empty`: the last reminder |
| **`club`** | Only to sort by: where the money is owed |

### Products, prices and rules

Everything a club sells, asks for and says is in one list. Name the kinds you want, such as `where=kind:any:plan,pack`.

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by. A price has the name of what it is for |
| **`kind`** | `any`, `none`: the codes of `/v1/content/kinds`, such as `plan`, `price` or `freeze_policy` |
| **`state`** | `any`, `none`: `live`, `later` when its day has not come, `draft` when it was never published, `not_applied` when it was published before Harbor followed it, `gone` when it is not offered any more |
| `draft` | `any`, `none`, `empty`: how far its draft is, `writing`, `asked`, `sent_back` or `approved` |
| `club_id` | `any`, `none`: for this club or for every club |
| **`club`** | Only to sort by. What is for every club comes first |
| **`price`** | `over`, `under`, `empty` |
| **`members`** | `over`, `under`: memberships on a plan, frozen ones included. It needs the permission `people.read` |
| **`billed`** | `over`, `under`: what the members of a plan are billed a month. It needs the permission `billing.read` |
| **`starts_on`**, **`ends_on`** | `from`, `to`, `empty`: the first and the last day of a price or a discount |
| **`changes_on`** | `from`, `to`, `empty`: the day the price changes |
| **`changed_at`** | `from`, `to` |

The price of a product is the one of the club in `scope`. Without `scope` it is the one that counts at most clubs.

### Rules

What each rule says is in `says`, in words. Kinds of freeze and reasons are in this list too. Name the kinds you want, such as `where=kind:any:freeze_policy`.

| Field | Operators |
| --- | --- |
| **`name`**, **`club`**, **`plans`**, **`freeze_kind`**, **`changed_by`** | Only to sort by. What is for every club or plan comes first |
| **`kind`** | `any`, `none`: `freeze_policy`, `cancel_policy`, `plan_change`, `exception_rule`, `freeze_kind`, `reason` |
| **`state`** | `any`, `none`: `live`, `later`, `draft`, `not_applied`, `gone` |
| `draft` | `any`, `none`, `empty`: `writing`, `asked`, `sent_back` or `approved` |
| **`asked_at`** | `from`, `to`, `empty`: since when it waits for a second person |
| `club_id`, `plan_id` | `any`, `none`: for this one or for every one |
| **`days_a_year`**, **`max_days`**, **`times_a_year`**, **`second_days`** | `over`, `under`, `empty`: a rule without a limit has none |
| **`cooling_days`** | `over`, `under` |
| **`amount`** | `over`, `under`, `empty`: the fee for a freeze, or from what amount an exception needs a second person |
| **`changed_at`** | `from`, `to` |

### What everything costs

One row for each product that is sold today, with its lowest and its highest price.

| Field | Operators |
| --- | --- |
| **`name`**, **`club`** | Only to sort by |
| **`kind`** | `any`, `none`: `plan`, `pack`, `service`, `fee`, `retail` |
| `club_id` | `any`, `none`: sold there |
| **`lowest`**, **`highest`** | `over`, `under` |
| **`prices`** | `over`, `under`: how many prices it has, those that begin later included |
| **`clubs`** | `over`, `under`: clubs that have a price for it today |
| **`missing`** | `over`, `under`: clubs that sell it and have no price. `where=missing:over:0` finds them |
| **`next_on`** | `from`, `to`, `empty`: the next day one of its prices changes, begins or ends |

A price in another currency than the club's does not count there. `/v1/content/{id}/prices` has what one product costs at each club.

### Club hours

One row for each club that is not closed.

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by |
| `club_id` | `any`, `none` |
| `set` | `is`: somebody wrote its hours |
| **`next_on`** | `from`, `to`, `empty`: the next day with other hours, such as a holiday |
| **`changed_at`** | `from`, `to` |

### Staff

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by |
| **`number`** | `empty` |
| `role_id`, `club_id`, `region_id` | `any`, `none` |
| `every_club` | `is`: has a role that counts at every club |
| `can` | `any`, `none`, with a [permission](keys-and-rules.md) such as `can:any:billing.refund`. With `scope` it asks about that club |
| `status` | `any`, `none`: `active`, `invited`, `waiting` for a role, `off` |
| `two_step` | `is`: signs in with a second step |
| `signs_in` | `any`, `none`, `empty`: the id of a directory, or `password` |
| `waits_for_directory` | `is`: has a role that needs the company directory, and has not signed in with it |
| `only_password` | `is`: no company directory that is on knows them, and they are not invited to one. The emergency administrator is left out |
| `invitable_to` | `any`, `none`, with the id of a directory: the same people, if it takes their email address |
| **`last_seen`** | `from`, `to`, `empty` |

### Coaches

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by |
| `status` | `any`, `none`: `active`, `left` |
| `club_id`, `region_id`, `qualification_id` | `any`, `none` |
| `activity_id` | `any`, `none`: holds what this class asks for |
| **`runs_out`** | `from`, `to`, `empty`: the first day one of their qualifications ends |
| **`next_week`** | `over`, `under`: classes in the next seven days |
| `signs_in` | `is`: has an account of their own |

### Clubs

| Field | Operators |
| --- | --- |
| **`name`**, **`country`** | Only to sort by |
| `state` | `any`, `none`: `planned`, `open`, `closed` |
| **`active`**, **`frozen`** | `over`, `under`: memberships. They need the permission `people.read` |
| **`owing`**, **`no_way_to_pay`** | `over`, `under`: people and companies who owe, and the members at home there without a payment method. They need the permission `billing.read` |
| **`overdue`**, **`monthly`** | Only to sort by: what should have been paid by now, and what is billed a month. They need the permission `billing.read` |

`sort=-overdue` begins with the clubs of the currency most clubs use, then come those of the next. Clubs where Harbor bills nobody and has nothing open come last. `billed_by` says who bills there. It is `some_members` where Harbor bills only some, and then the amounts are what Harbor itself bills and is owed.

### Companies

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by |
| `agreement` | `any`, `none`: `current`, `ends_soon` in the next 60 days, `starts` later, `none` |
| **`until`** | `from`, `to`, `empty`: the last day of its agreement |
| **`people`** | `over`, `under`: people on its list |
| **`memberships`** | `over`, `under`: memberships it helps to pay for |

### Planned changes of memberships

`search` finds the people on the membership.

| Field | Operators |
| --- | --- |
| **`on`** | `from`, `to`: the day it takes effect. For somebody who leaves it is their last day |
| **`name`**, **`club`** | Only to sort by |
| `kind` | `any`, `none`: `freeze`, `unfreeze`, `cancel`, `buy_out`, `cool_off`, `change_plan`, `transfer_club`, `transfer_person`, `change_payer`, `extend`, `free_days`, `price`, `add_person`, `remove_person`, `add_addon`, `end_addon`, `start_share`, `end_share` |
| `club_id` | `any`, `none` |
| `person_id` | `any`, `none`: somebody on the membership |

### Price increases

`search` finds the plan, the club or the reason. The list has none that was dropped. One for every club is only there for those who look after them all.

| Field | Operators |
| --- | --- |
| **`created`** | `from`, `to` |
| **`name`**, **`club`** | Only to sort by |
| **`effective_on`** | `from`, `to` |
| `status` | `any`, `none`: `draft`, `scheduling`, `stands_still`, `planned`, and `in_effect` from its day on |
| `club_id` | `any`, `none`, `empty`: it is for every club |
| `plan_id` | `any`, `none` |

### Invoices and credit notes

`search` finds a number, a member or a company.

| Field | Operators |
| --- | --- |
| **`issued_on`** | `from`, `to` |
| **`due_on`** | `from`, `to`: when the next open part has to be paid |
| `status` | `any`, `none`: `open`, `overdue`, `paid`, `written_off`, `credited`, `credit_note` |
| `club_id` | `any`, `none` |
| `run_id` | `any`, `none`, `empty`: the billing run that made it |
| **`open`** | `over`, `under`, `empty`: what is still to be paid |
| `total` | `over`, `under` |

### Payments

`search` finds a sum, a day, the last four digits of a card, the number of an invoice or of a payout, a reference, and the name of a member or a company. Send several words to narrow it down: `search=moss 129.00`.

| Field | Operators |
| --- | --- |
| **`on`** | `from`, `to`: the day it was made, on the clock of its club |
| **`paid_twice`** | Only to sort by. `sort=-paid_twice,-on` begins with money that came twice and waits for a decision |
| `status` | `any`, `none`: `paid` for what is still paid, `refunded` in whole or in part, `taken_back` by the bank or disputed, `declined`, `open` for ones without an answer, `look` for ones a person should look at |
| `club_id` | `any`, `none` |
| `how` | `any`, `none`: `card`, `bank`, `cash`, `check`, `wire` |
| `amount` | `over`, `under`: what was taken, or what was asked for where nothing was taken |

### Billing of each club

Without `sort`, the clubs where something waits for somebody come first.

| Field | Operators |
| --- | --- |
| **`name`** | Only to sort by |
| **`waits`** | `over`, `under`, `empty`: everything that waits for somebody, also payers a billing run left out and who still owe something for those days |
| **`not_billed`** | `over`, `under`, `empty`: months nobody was billed for, one for each payer |
| **`to_match`** | `over`, `under`, `empty`: payout lines and deposits that do not match, and payments that no payout has named in time |
| **`to_deposit`** | `over`, `under`, `empty`: cash, checks and wires that are in no deposit |
| **`last_payout`** | `from`, `to`, `empty` |
| **`missing`** | `any`, `none`, `empty`: `provider`, `address` |

## Move through the pages

The answer has `next` for the rows below and `prev` for those above. Send `next` as `after`, or `prev` as `before`, with the same question. A place belongs to its question: with another one the answer is `422`.

`starts` begins the page at a value of the first field in `sort`. `sort=name&starts=M` begins with the names in M.

The first page also has `total`. Up to 10,000 rows it is always counted. For more it can be an estimate, and then `exact` is `false`.

The first page of who owes and of the invoices has `sums` as well: an amount for each currency, over every row the question finds. For invoices that is what is still to be paid, and with `where=status:any:paid` their total. When adding up or counting takes longer than the page, the page comes without the sums or with an estimated count, and `sums_later` is `true`. Then ask the same question with `only=sums`: the answer has the sums and the exact count, and no rows. Over very many rows even that can take too long, and then `sums` is missing or `total` is null. To add up a few rows, ask for them by id: `where=id:any:` with the ids.

To draw a scroll bar, ask the same question at the address that ends in `/marks`. It gives about a hundred places, spread evenly over the list. Each has an `after` that opens the list there. For a closer look at one part, send the `after` of one place as `after` and that of the next as `until`.

## Save a view

A view keeps a question under a name. `query` is what stands behind the `?` of the address. Harbor keeps its `where`, `search` and `sort`.

```http
POST /v1/views
{ "list": "people", "name": "Frozen members", "query": "where=status:any:frozen&sort=name" }
```

`GET /v1/views?list=people` gives your own views and the shared ones. To share a view, send `"shared": true`. That needs the permission `settings.manage` at every club.

A shared view can ask for something that you may not see, such as a club you do not look after. Then `query` holds the rest, and `left_out` names the fields that are missing.

## Write a list to a file

Send the question to `/v1/list-exports` as JSON. `list` is `people`, `unpaid`, `invoices`, `payments`, `companies`, `membership-changes`, `price-increases`, `billing/clubs`, `staff`, `instructors`, `content`, `prices`, `club-hours`, `desk/entries` or `stock`. `lists` in the answer of `/v1/session` names those you may use.

```http
POST /v1/list-exports
{ "list": "people", "where": ["status:any:frozen"], "sort": "name", "columns": ["name", "email"] }
```

The answer is `202` with a `job_id`. Read `/v1/jobs/{job_id}` until its `state` is `done`, then open the address in `file`. Only the person who asked can open it, for a day, and it is deleted within about a day.

- With `"dry_run": true` nothing is written. The answer says how many rows there are.
- The file holds the clubs where you have both the permission of the list and `export.read`. `clubs_left_out` counts the others.
- A column that needs a permission you do not have at all of these clubs is not in the file, such as what members owe. `columns_left_out` names it.
- Text that a spreadsheet would run as a formula has a `'` in front of it. That includes phone numbers that start with `+`. Amounts and numbers stay numbers.
- Harbor reads your permissions again when it writes the file and when you open it.
- A file about people needs a sign in within the last ten minutes, once to ask for it and once to open it. Without one the answer is `403` with the type `prove_again`. `content`, `prices`, `price-increases`, `billing/clubs`, `club-hours` and `stock` need none.
- `/v1/jobs/{job_id}/link` gives an address that a browser can download the file from. It is good for one minute.

## Do one thing to many rows

`GET /v1/bulk` names what you may do. `club-hours.day` gives clubs other hours on one day. First look, and nothing changes:

```http
POST /v1/bulk/club-hours.day
{ "select": { "ids": ["0190a000-0000-7000-8000-000000000001"] }, "set": { "on": "2030-12-24", "closed": true, "why": "Christmas Eve" }, "dry_run": true }
```

The answer says how many rows were chosen (`count`), for how many it can be done (`can`), and why the others are left out (`cannot`). `rows` shows the first ones as they are and as they will be. Send `show` with the `key` of a reason to see the rows it holds for.

Then send the same without `dry_run`, with the `mark` of that answer. Harbor does exactly what it showed. If anything has changed since, the answer is `409` with `look_again`, and nothing was done. A mark lasts an hour and works once.

Up to 100 rows are done before the answer. More go on as a job in parts of 100, and 10,000 is the most. `/v1/jobs/{id}/problems` lists the rows that could not be done, and why.

For `club-hours.day`, `set` has `on`, and either `closed` or both `opens` and `closes`. `why` is what members read. You need `content.write` and `content.publish` at each club.

`unbilled.bill` bills members for a month that was missed, and `unbilled.let-go` decides not to. The ids are memberships. `set` has `club_id`, `month`, and `amounts` with the amount of each membership from `GET /v1/billing/unbilled`. A line with `joining_fee` goes into `joining_fees` the same way, and has an invoice of its own. If an amount has changed since, that member is left out. `unbilled.let-go` also takes a `reason`. You need `billing.read` and `billing.write` at the club, and a sign in within the last ten minutes. Letting go more in a day than the club's limit also needs `billing.refund`.

Views, exports, jobs and work on many rows belong to a person who signed in. An API key is answered with `403`.

| List | Columns |
| --- | --- |
| Members | `name`, `status`, `owes`, `plan`, `club`, `needs`, `phone`, `email`, `joined`, `age`, `company` |
| Who owes | `name`, `club`, `owes`, `late_days`, `why`, `card`, `tries`, `told_on`, `phone`, `email`, `plan`, `invoices` |
| Invoices and credit notes | `name`, `payer`, `club`, `status`, `open`, `total`, `due_on`, `issued_on` |
| Payments | `name`, `club`, `on`, `how`, `reference`, `status`, `why`, `refunded`, `amount` |
| Companies | `name`, `until`, `contact`, `email`, `people`, `memberships` |
| Planned changes of memberships | `name`, `club`, `kind`, `text`, `on`, `by`, `reason`, `plan` |
| Price increases | `name`, `club`, `how`, `effective_on`, `status`, `members`, `more`, `reason`, `by`, `created` |
| Billing of each club | `name`, `waits`, `first`, `month`, `state`, `payers`, `total`, `not_billed`, `months`, `to_match`, `last_payout`, `to_deposit`, `missing`, `currency` |
| Staff | `name`, `email`, `status`, `roles`, `last_seen`, `two_step` |
| Coaches | `name`, `status`, `clubs`, `qualifications`, `next_week` |
| Records | `name`, `kind`, `price`, `club`, `members`, `billed`, `starts_on`, `ends_on`, `changes_on`, `summary`, `state`, `changed_at`, `changed_by` |
| Prices | `name`, `kind`, `club`, `lowest`, `highest`, `prices`, `clubs`, `missing`, `next_on` |
| Club hours | `name`, `today`, `next_on`, `why`, `phone`, `changed_at`, `changed_by` |
| Check-ins | `happened_at`, `name`, `number`, `answer`, `reason`, `note`, `point`, `how`, `club`, `by` |
| Stock | `name`, `category`, `club`, `barcode`, `price`, `on_hand`, `low_at`, `missing` |

`name` brings the number of the person with it, and a column with an amount brings its currency. In the list of who owes it also says whether the payer is a person or a company. A company has no number, phone or membership there.

## Find one while somebody types

An address that begins with `/v1/find/` gives the few rows that fit what was typed: `/v1/find/people?search=ada`. There is one for `people`, `plans`, `clubs`, `regions`, `companies`, `staff` and `coaches`. Companies need `billing.read` or `memberships.write` as well as `people.read`. Each row says what to show beside the name.

- `can` is `false` when Harbor would refuse the choice. `problem` says why.
- `asks_reason` is `true` when the choice needs a reason.
- `ids` gives the names of ids you have already.
- `more` is `true` when there are others. Let the person type another letter.

For a coach, send `club_id`, `activity_id`, `starts_local` and `minutes` as well. Then the rows say who is free at that hour and who is qualified.
