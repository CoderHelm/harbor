<!-- Written by `harbor import format`. Change crates/harbor-core/src/format.rs instead. -->

# Import format, version 1

A folder, or a zip of it, with `harbor.json` and any of the files below. [Moving your data](spec/05-moving-your-data.md) explains how a move goes.

## Rules for every file

- CSV with a heading row, commas and UTF-8. Quote a value that holds a comma, a quote or a new line.
- Columns can be in any order. Leave out optional columns you do not have. A column Harbor does not know is reported and ignored.
- An empty value means not known.
- `id` is the row's key in your old system. It is how a later import recognizes the row, so it must not change between exports.
- A row can point at a row loaded earlier from the same source, so a later folder may hold only what changed.
- Within version 1, files and optional columns are only added.

## harbor.json

```json
{
  "format": "harbor-import",
  "version": 1,
  "source": "old-system"
}
```

`source` is a short name for the old system: lower case letters, digits and dashes. Use the same one every time. The name `harbor` is kept for Harbor's own exports, whose ids are kept as they are.

## clubs.csv

Each location.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `name` | Yes | What members call it | Text, up to 200 characters |
| `time_zone` | Yes | Such as `America/New_York` or `Europe/Lisbon` | Time zone name |
| `currency` | Yes | The currency it charges in | Three letters, such as `USD` |
| `country` | Yes | Two letters, such as `US` | Two letters |

## people.csv

Everyone: members, children, parents who only pay. No email is needed.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `first_name` | Yes | First name | Text, up to 200 characters |
| `last_name` | Yes | Last name | Text, up to 200 characters |
| `preferred_name` |  | What they like to be called | Text, up to 200 characters |
| `birth_date` |  | Birth date | Date, `YYYY-MM-DD` |
| `adult_said` |  | Whether staff know them to be an adult. Only counts without a birth date | `true` or `false` |
| `category` |  | Your own grouping, such as `student` or `staff` | Text, up to 100 characters |
| `home_club_id` |  | The club they mostly use | An `id` in `clubs.csv` |
| `status` |  | `active` when left empty | One of `active`, `closed` |
| `joined_on` |  | When they first joined | Date, `YYYY-MM-DD` |

## old_ids.csv

Other keys a person is known by: a card number, or an id from a system before the last one. The `id` in `people.csv` is kept without being listed here.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `person_id` | Yes | Whose key it is | An `id` in `people.csv` |
| `system` | Yes | A short name for where the key is from, such as `card` | Text, up to 100 characters |
| `value` | Yes | The key. Unique within its system | Text, up to 200 characters |

## contacts.csv

Emails, phones and addresses. A person can have several, and two people can share one.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `person_id` | Yes | Whose it is | An `id` in `people.csv` |
| `kind` | Yes | What it is | One of `email`, `phone`, `address` |
| `value` |  | The email or the phone. Needed for both, and empty for an address | Text, up to 320 characters |
| `label` |  | Such as `home`, `work` or `emergency` | Text, up to 100 characters |
| `line1` |  | Address, first line | Text, up to 200 characters |
| `line2` |  | Address, second line | Text, up to 200 characters |
| `city` |  | City | Text, up to 200 characters |
| `region` |  | State, province or region | Text, up to 200 characters |
| `postal_code` |  | Postal code | Text, up to 40 characters |
| `country` |  | Two letters | Two letters |
| `is_primary` |  | The one to use first. At most one of each kind for a person | `true` or `false` |

## households.csv

People who share a home. A household grants no rights by itself.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `name` | Yes | Such as `Okafor family` | Text, up to 200 characters |
| `primary_person_id` | Yes | The person to talk to first | An `id` in `people.csv` |

## household_members.csv

Each person in a household, including the primary person.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `household_id` | Yes | The household | An `id` in `households.csv` |
| `person_id` | Yes | The person | An `id` in `people.csv` |
| `role` |  | `other` when left empty | One of `primary`, `partner`, `child`, `other` |
| `joined_on` |  | First day | Date, `YYYY-MM-DD` |
| `left_on` |  | Last day, if they left | Date, `YYYY-MM-DD` |

## relationships.csv

What one person may do for another.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `from_person_id` | Yes | The person who holds the rights | An `id` in `people.csv` |
| `to_person_id` | Yes | The person they are held over | An `id` in `people.csv` |
| `kind` | Yes | The kind of tie | One of `guardian`, `partner`, `caregiver`, `booking_delegate`, `payer` |
| `rights` |  | Separated by spaces. When left empty, the usual rights of that kind | Any of `book_for`, `pay_for`, `view`, `sign_for`, `pick_up` |
| `starts_on` |  | First day | Date, `YYYY-MM-DD` |
| `ends_on` |  | Last day | Date, `YYYY-MM-DD` |

## plans.csv

What people hold.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `name` | Yes | What members see | Text, up to 200 characters |
| `description` |  | What it includes | Text, up to 2000 characters |
| `billing_cadence` | Yes | How often it is billed | One of `once`, `monthly`, `yearly` |
| `commitment_months` |  | Months a member agrees to stay | Whole number |
| `notice_days` |  | Days of notice to cancel | Whole number |
| `people_covered` |  | How many people one membership covers. `1` when left empty | Whole number |

## memberships.csv

Each membership and who pays for it. Who it covers is in the next file.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `plan_id` | Yes | The plan | An `id` in `plans.csv` |
| `club_id` | Yes | The club it is billed at | An `id` in `clubs.csv` |
| `payer_person_id` | Yes | Who pays. They need not be covered | An `id` in `people.csv` |
| `state` | Yes | Where it stands today | One of `pending`, `active`, `frozen`, `ended` |
| `starts_on` | Yes | First day | Date, `YYYY-MM-DD` |
| `ends_on` |  | Last day. Needed when it has ended | Date, `YYYY-MM-DD` |
| `commitment_ends_on` |  | Last day of the commitment | Date, `YYYY-MM-DD` |
| `billed_through` |  | Last day already billed. A membership that began before today needs it at a club Harbor bills. When nothing was billed yet, the day before it began | Date, `YYYY-MM-DD` |
| `amount` | Yes | Price each billing period before tax, such as `129.00` | Amount |
| `currency` | Yes | Currency of the amount | Three letters, such as `USD` |
| `payment_method_id` |  | The `id` in `payment_methods.csv` it is charged to. Leave it empty when the payer's default is used | Text, up to 200 characters |

## membership_people.csv

Everyone a membership covers. The holder is listed too.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `membership_id` | Yes | The membership | An `id` in `memberships.csv` |
| `person_id` | Yes | The person covered | An `id` in `people.csv` |
| `role` |  | `holder` when left empty | One of `holder`, `covered` |
| `starts_on` |  | First day. The membership's when left empty | Date, `YYYY-MM-DD` |
| `ends_on` |  | Last day | Date, `YYYY-MM-DD` |

## freezes.csv

Past, current and coming freezes.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `membership_id` | Yes | The membership | An `id` in `memberships.csv` |
| `starts_on` | Yes | First day | Date, `YYYY-MM-DD` |
| `ends_on` |  | Last day. Empty when it is open | Date, `YYYY-MM-DD` |
| `reason` |  | Why | Text, up to 500 characters |

## payment_methods.csv

References held by your payment provider. **Never a card or bank account number.** A row that seems to hold a card number is refused.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `payer_person_id` | Yes | Who pays with it | An `id` in `people.csv` |
| `club_id` | Yes | The club it is used at | An `id` in `clubs.csv` |
| `provider` | Yes | The payment provider | Text, up to 100 characters |
| `token_ref` | Yes | The provider's reference for the stored method | Text, up to 300 characters |
| `payer_ref` |  | The provider's reference for the payer | Text, up to 300 characters |
| `kind` | Yes | What it is | One of `card`, `bank` |
| `label` |  | What the member sees, such as `Visa ending 4242` | Text, up to 100 characters |
| `expires_on` |  | Last day it can be used | Date, `YYYY-MM-DD` |
| `is_default` |  | The one to charge when a membership names none. When two are marked for a payer at a club, neither is used until somebody chooses | `true` or `false` |
| `last_four` |  | The last four digits, to prove it is the right one | Text, up to 4 characters |
| `agreed_on` |  | The day the payer agreed to be charged with it | Date, `YYYY-MM-DD` |
| `ended_on` |  | The day it stopped being used. Empty while it works | Date, `YYYY-MM-DD` |
| `merchant_account` |  | The provider's account it is stored in, when there are several | Text, up to 100 characters |

## price_changes.csv

Free periods and prices that change on a day. The usual price stays in `memberships.csv` and comes back when a change ends.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `membership_id` | Yes | The membership | An `id` in `memberships.csv` |
| `starts_on` | Yes | First day | Date, `YYYY-MM-DD` |
| `ends_on` |  | Last day. Empty when it stays | Date, `YYYY-MM-DD` |
| `amount` | Yes | The price in that time. `0` for a free period | Amount |
| `currency` | Yes | Currency of the amount | Three letters, such as `USD` |
| `reason` |  | Why, such as `Two months free on joining` | Text, up to 500 characters |

## invoices.csv

Bills made before Harbor, kept to read. They change no balance: what is owed comes from `balances.csv`, and what is open here is held against it. One part of an installment plan is one row with its own `due_on`.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `payer_person_id` | Yes | Who it was sent to | An `id` in `people.csv` |
| `club_id` | Yes | The club | An `id` in `clubs.csv` |
| `membership_id` |  | The membership it was for | An `id` in `memberships.csv` |
| `number` |  | The number on it | Text, up to 100 characters |
| `description` |  | What it was for | Text, up to 500 characters |
| `issued_on` | Yes | Its date | Date, `YYYY-MM-DD` |
| `due_on` |  | The day it is due | Date, `YYYY-MM-DD` |
| `period_from` |  | First day it pays for | Date, `YYYY-MM-DD` |
| `period_to` |  | Last day it pays for | Date, `YYYY-MM-DD` |
| `amount` | Yes | The whole of it, with tax | Amount |
| `open` |  | What is still to be paid. `0` when left empty | Amount |
| `currency` | Yes | Currency of the amounts | Three letters, such as `USD` |

## payments.csv

Payments taken before Harbor, kept to read. They change no balance. The rows marked `recurring` are the old system's own runs, and Harbor is held against the last one before it charges anybody.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `payer_person_id` | Yes | Who paid | An `id` in `people.csv` |
| `club_id` | Yes | The club | An `id` in `clubs.csv` |
| `membership_id` |  | The membership it paid for. Without it a payment taken twice is harder to see | An `id` in `memberships.csv` |
| `invoice_id` |  | The bill it paid | An `id` in `invoices.csv` |
| `paid_on` | Yes | The day it was asked for | Date, `YYYY-MM-DD` |
| `period_from` |  | First day it pays for | Date, `YYYY-MM-DD` |
| `period_to` |  | Last day it pays for | Date, `YYYY-MM-DD` |
| `kind` | Yes | How it was paid | One of `card`, `bank`, `cash`, `check`, `other` |
| `cause` |  | `recurring` for a run, `joining` for the first payment, `desk` when somebody paid in person. `other` when left empty | One of `recurring`, `joining`, `desk`, `other` |
| `result` | Yes | What became of it | One of `paid`, `declined`, `pending` |
| `amount` | Yes | How much was asked for | Amount |
| `refunded` |  | How much of it was given back | Amount |
| `currency` | Yes | Currency of the amounts | Three letters, such as `USD` |
| `payment_method_id` |  | The `id` in `payment_methods.csv` it was charged to | Text, up to 200 characters |
| `provider` |  | The payment provider | Text, up to 100 characters |
| `payment_ref` |  | The provider's reference for the payment. Needed to refund it from Harbor | Text, up to 300 characters |
| `merchant_account` |  | The provider's account it was taken in | Text, up to 100 characters |
| `dispute` |  | Set when the payer's bank disputed it | One of `open`, `won`, `lost` |

## balances.csv

What each payer owes, or has in credit. One row for each payer and club.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `person_id` | Yes | The payer | An `id` in `people.csv` |
| `club_id` | Yes | The club | An `id` in `clubs.csv` |
| `amount` | Yes | What they owe. Negative when they have credit | Amount |
| `currency` | Yes | Currency of the amount | Three letters, such as `USD` |
| `as_of` | Yes | The day it was true | Date, `YYYY-MM-DD` |

## notes.csv

Notes staff wrote about a person.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `person_id` | Yes | Who it is about | An `id` in `people.csv` |
| `body` | Yes | The note | Text, up to 10000 characters |
| `author` |  | Who wrote it | Text, up to 200 characters |
| `written_at` | Yes | Such as `2030-01-15T14:02:11Z` | Time with its zone |

## packs.csv

Sessions somebody bought ahead, such as ten classes. They were paid for before Harbor, so a row holds no price and nobody is charged for it.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `person_id` | Yes | Whose it is | An `id` in `people.csv` |
| `club_id` | Yes | The club it was bought at | An `id` in `clubs.csv` |
| `name` | Yes | What members see, such as `Ten classes` | Text, up to 200 characters |
| `good_for` | Yes | What its sessions are for | One of `classes`, `coaching` |
| `sessions` | Yes | How many were bought. When only what is left is known, put that here | Whole number |
| `used` |  | How many of them are used. `0` when left empty | Whole number |
| `bought_on` |  | The day it was bought | Date, `YYYY-MM-DD` |
| `ends_on` |  | The last day it can be used. Empty when it has no end | Date, `YYYY-MM-DD` |
| `every_club` |  | Whether it is good at every club. When left empty, only at its own club and those in the next file | `true` or `false` |
| `shared` |  | Whether others in the household may use it. `false` when left empty | `true` or `false` |

## pack_clubs.csv

The other clubs a pack is good at, when it is not every club.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `pack_id` | Yes | The pack | An `id` in `packs.csv` |
| `club_id` | Yes | A club it is good at | An `id` in `clubs.csv` |

## class_types.csv

Each kind of class. Harbor uses this once, to find the class with the same name or to make it. From then on its name and page are written in Harbor.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `name` | Yes | What members see | Text, up to 200 characters |
| `description` |  | What it is | Text, up to 5000 characters |
| `minutes` | Yes | How long it usually is, from 5 to 1440 | Whole number |
| `capacity` | Yes | How many places it usually has | Whole number |

## rooms.csv

Where classes are. Found by its name at the club, or made, once.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `club_id` | Yes | The club it is in | An `id` in `clubs.csv` |
| `name` | Yes | Such as `Studio 2` | Text, up to 200 characters |
| `holds` |  | How many people fit | Whole number |

## coaches.csv

Who teaches. Found by name, or made, once.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `name` | Yes | First and last name | Text, up to 200 characters |

## class_series.csv

Classes that repeat every week. Harbor makes nothing from a series until it runs that kind of class.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `class_type_id` | Yes | The kind of class. It stays the same for a series | An `id` in `class_types.csv` |
| `club_id` | Yes | The club. It stays the same for a series | An `id` in `clubs.csv` |
| `weekdays` | Yes | Separated by spaces | Any of `mon`, `tue`, `wed`, `thu`, `fri`, `sat`, `sun` |
| `at_time` | Yes | When it starts on the club's own clock, such as `18:30` | Text, up to 5 characters |
| `minutes` |  | How long it is, when it is not as usual | Whole number |
| `capacity` |  | How many places, when it is not as usual | Whole number |
| `room_id` |  | Where | An `id` in `rooms.csv` |
| `coach_id` |  | Who usually teaches it | An `id` in `coaches.csv` |
| `starts_on` | Yes | First day | Date, `YYYY-MM-DD` |
| `ends_on` |  | Last day. Empty when it goes on | Date, `YYYY-MM-DD` |

## class_sessions.csv

Each class on its day. Send at least every one ahead that people can book.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `class_type_id` | Yes | The kind of class | An `id` in `class_types.csv` |
| `club_id` | Yes | The club | An `id` in `clubs.csv` |
| `series_id` |  | The series it belongs to | An `id` in `class_series.csv` |
| `series_date` |  | The day it stands for in its series, when it was moved to another day | Date, `YYYY-MM-DD` |
| `starts_at` | Yes | Such as `2030-01-15T18:30:00-05:00` | Time with its zone |
| `minutes` |  | How long it is, when it is not as usual | Whole number |
| `capacity` |  | How many places, when it is not as usual | Whole number |
| `room_id` |  | Where | An `id` in `rooms.csv` |
| `coach_id` |  | Who teaches it that day | An `id` in `coaches.csv` |
| `state` |  | `open` when left empty | One of `open`, `cancelled` |
| `cancel_reason` |  | What members were told | Text, up to 500 characters |

## class_bookings.csv

Everyone booked into a class or waiting for it. Nobody is charged and no pack is used for these.

| Column | Needed | What goes in it | Format |
| --- | --- | --- | --- |
| `id` | Yes | The row's key in the old system. Unique in this file and the same in every export | Text, up to 200 characters |
| `session_id` | Yes | The class on its day | An `id` in `class_sessions.csv` |
| `person_id` | Yes | Who goes | An `id` in `people.csv` |
| `state` | Yes | Where it stands | One of `booked`, `waiting`, `attended`, `no_show`, `cancelled` |
| `late` |  | Cancelled too late | `true` or `false` |
| `booked_at` | Yes | When it was made. This is also the place in the waiting list | Time with its zone |
