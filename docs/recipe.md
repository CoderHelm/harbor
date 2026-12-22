# Recipes, version 1

A recipe tells Harbor how to read another system's database. It is one text file in [TOML](https://toml.io), with one SELECT for each file of the [import format](import-format-v1.md). It holds no address, no password and no member, so it can be shared with every club that uses the same system.

Harbor comes with no recipe for a real product.

## An example

Harbour Desk does not exist. Its tables look nothing like Harbor's.

```toml
version = 1
source = "harbour-desk"
engine = "postgres"

[fresh]
select = "SELECT max(finished) FROM desk.refreshes"
at_most_minutes = 180

[files.clubs]
select = """
SELECT site_no AS id, title AS name, clock AS time_zone, 'USD' AS currency, 'US' AS country
FROM desk.sites
"""

[files.people]
select = """
SELECT no AS id,
  trim(split_part(names, ',', 2)) AS first_name,
  split_part(names, ',', 1) AS last_name,
  born AS birth_date,
  touched AS _changed
FROM desk.folk
"""
days = { birth_date = "America/New_York" }

[files.memberships]
select = """
SELECT no AS id, sku AS plan_id, site_no AS club_id, holder AS payer_person_id,
  CASE status WHEN 1 THEN 'active' WHEN 9 THEN 'ended' END AS state,
  begins AS starts_on, finishes AS ends_on, paid_to AS billed_through, cents AS amount, 'USD' AS currency, touched AS _changed
FROM desk.agreements
"""
clocks = { starts_on = "UTC", ends_on = "UTC" }
days = { starts_on = "America/New_York", ends_on = "America/New_York" }
minor = ["amount"]

[files.companies]
select = "SELECT firm_no AS id, title AS name, 'invoice' AS collect, days_to_pay AS terms_days FROM desk.firms"

[files.membership_payers]
select = """
SELECT no AS id, agreement AS membership_id, folk_no AS person_id, firm_no AS company_id,
  CASE part WHEN 'SUM' THEN 'amount' WHEN 'PCT' THEN 'percent' WHEN 'REST' THEN 'rest' END AS pays,
  cents AS amount, CASE part WHEN 'SUM' THEN 'USD' END AS currency, hundredths AS percent
FROM desk.sharing
"""
minor = ["amount"]

[[checks]]
file = "people"
select = "SELECT count(*) FROM desk.folk"

[[checks]]
file = "memberships"
sum = "amount"
select = "SELECT sum(cents) FROM desk.agreements"
```

A complete one, with contacts, plans and balances, is in [the tests](../crates/harbor-server/tests/connect/desk.toml).

## At the top

| | Needed | |
| --- | --- | --- |
| `version` | Yes | `1` |
| `source` | Yes | A short name for the system: small letters, digits and hyphens. The same as in Harbor, and the same every time |
| `engine` | Yes | `postgres` for PostgreSQL and what speaks its language, `mysql` for MySQL and MariaDB |
| `look_back_minutes` | | How far before the newest data in Harbor a read of changes starts. A day when left out |

## `[fresh]`

How old the data there is. Leave it out only if nothing there says so.

| | Needed | |
| --- | --- | --- |
| `select` | Yes | One row with one time: when the data was last refreshed |
| `at_most_minutes` | Yes | Older than this, nothing is taken |
| `clock` | When the time has no zone | Whose clock it is on, such as `UTC` |

With it, Harbor does not bring the same data twice, and notices when the data was refreshed in the middle of a read.

Take the time from a table that the refresh itself writes. **Never use the clock, such as `now()`, or the newest change of a member.** Harbor relies on this time to know that it has seen a change over there.

## `[files.<name>]`

`<name>` is a file of the import format without `.csv`. Leave out the files you have nothing for.

**`select`** gives the columns of that file, by their names in the format. Every column the format needs has to be there. A name that starts with `_` is for Harbor and does not go into the file:

- **`_changed`**: when the row last changed. With it, most reads bring only what is new. Without it, the file is read whole every time, which is right for small tables and for anything that is worked out, such as a balance. Use it only when every change of the row moves it. If the row is put together from several tables, take the latest of their times with `greatest`.
- **`_zone`**: a time zone for this row, for clubs in several zones.

**`days`** is for a day that is kept as a time. Many systems keep 15 January as the midnight it began at, and on another clock that midnight is still 14 January. `days` says on whose clock the day begins, so it never moves.

**`clocks`** is for a time that is kept without its zone. It says whose clock it was written on. `_changed` can be in it too, and is on `UTC` when it is not.

Both take the name of a zone, such as `Europe/Lisbon`, or `row` for the one in `_zone`. A time that needs one of them and has none stops the read. Harbor does not guess.

**`minor`** lists amounts that are kept as whole cents. Other amounts are written out, such as `129.00`. A number that is not exact, such as `1.29e2`, stops the read, so turn a floating column into a decimal with its own rounding first.

**Who pays.** If several people or companies can share a bill there, write `[files.membership_payers]`, and `[files.companies]` for the companies in it. Everybody who pays for a membership gets a row, and the rows have to come to the whole price. Harbor refuses a membership where they do not, and bills nobody for it.

**Cards.** Give the payment provider's reference, never a number. Harbor refuses what looks like a card number.

## `[[checks]]`

What has to be true for the read to count. A check runs in the same moment as the read, when its file is read whole.

| | Needed | |
| --- | --- | --- |
| `file` | Yes | The file it is about |
| `select` | Yes | One row with one number |
| `sum` | | A column with amounts or numbers to add up, as the database has them. Without it, the rows are counted |

Write the check another way than the SELECT it checks. `count(*)` of the main table finds a join that lost or doubled rows.

## When you have none

`harbor recipe` looks at every table the reader may see, reads a few rows of each, and writes a first recipe:

```
harbor recipe harbour-desk.toml --source harbour-desk --engine postgres --time-zone America/New_York
```

It knows columns the same way as the page where you match the columns of files. What it cannot know, it says in the file. Read it line by line: a guess can be wrong, and it takes no table together with another.

Such a recipe gives **tables as they are** in place of files:

```toml
[tables.members]
select = "SELECT member_no, first, last, joined FROM front.members"
days = { joined = "Europe/Lisbon" }

[match.defaults]
time_zone = "Europe/Lisbon"
currency = "EUR"

[[match.tables]]
name = "members.csv"
subject = "people"
columns = { member_no = "person_id", first = "first_name", last = "last_name", joined = "joined_on" }
```

`days`, `clocks` and `_zone` work as above. Leave out `[match]`, and Harbor asks what each column is on the screen the first time, and remembers. `[match]` holds the same as the `mapping.json` you can download there.

Tables are read whole every time, because Harbor makes clubs and plans from all the rows together. For a large club, write files. A recipe has one or the other.

## What a SELECT may hold

Harbor takes each SELECT apart, refuses what is not on this list, and writes it anew before it is sent. Comments are dropped.

- Columns with names, `DISTINCT`, `CASE`, casts to the common types, `||`, arithmetic with numbers and dates, intervals
- Tables and views, joins that say on what, SELECTs inside a SELECT, `WITH`, `UNION`
- `WHERE`, `GROUP BY`, `HAVING`, `ORDER BY`, `LIMIT`, `IN`, `EXISTS`, `BETWEEN`, `LIKE`
- `OVER` with `PARTITION BY` and `ORDER BY`
- These functions, and no others: `abs`, `avg`, `btrim`, `ceil`, `ceiling`, `char_length`, `coalesce`, `concat`, `concat_ws`, `convert_timezone`, `convert_tz`, `count`, `current_date`, `current_timestamp`, `date`, `date_add`, `date_format`, `date_part`, `date_sub`, `date_trunc`, `dateadd`, `datediff`, `day`, `dense_rank`, `first_value`, `floor`, `from_unixtime`, `getdate`, `greatest`, `group_concat`, `hour`, `if`, `ifnull`, `initcap`, `lag`, `last_day`, `last_value`, `lead`, `least`, `left`, `length`, `listagg`, `lower`, `lpad`, `ltrim`, `make_date`, `max`, `md5`, `min`, `minute`, `mod`, `month`, `now`, `nullif`, `nvl`, `nvl2`, `rank`, `regexp_replace`, `replace`, `right`, `round`, `row_number`, `rpad`, `rtrim`, `second`, `split_part`, `str_to_date`, `string_agg`, `strpos`, `substr`, `substring`, `substring_index`, `sum`, `timestampadd`, `timestampdiff`, `to_char`, `to_date`, `to_number`, `to_timestamp`, `translate`, `trim`, `trunc`, `truncate`, `upper`, `year`

Harbor cannot see or count what a `WHERE` leaves out. Do not leave out members or memberships by their status there. Give every status, and let Harbor show which of them are paid for.

There can be one statement, and it can only read. No tables of the database itself, no functions in place of tables, no locks, no backslash in a text. Give the user no more rights than to read, all the same.
