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
| `billed_through` |  | Last day already billed | Date, `YYYY-MM-DD` |
| `amount` | Yes | Price each billing period before tax, such as `129.00` | Amount |
| `currency` | Yes | Currency of the amount | Three letters, such as `USD` |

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
| `is_default` |  | The one to charge. At most one for a payer at a club | `true` or `false` |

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
