# Matching columns

The details behind [step 2](02-match.md). You need this page when a match looks odd.

## Dates

`04/05/2026` is the fourth of May to some and the fifth of April to others. Harbor looks at the whole column: a single `23/05/2026` settles it. When no date in a file settles it, Harbor asks. Look one birthday up in your current system before you answer.

A date with a time is read in the time zone of the club.

## Words

Your system says `Winding Down`, `On Hold` or `PIF`. Harbor knows four states for a membership: active, frozen, not started and ended. It recognises the usual words for them, asks about the others, and can leave a row out.

| Your word | Choose |
| --- | --- |
| Cancelled, with a last day still ahead | **Active**. The end date does the rest |
| Cancelled, and over | **Ended** |
| Past due, collections, frozen by the desk | **Active**, and bring what they owe as a balance. Owing money is not a state of a membership |
| Medical, travel, paused | **Frozen**. Bring the dates, or Harbor does not know when it ends |
| Lead, prospect, guest | **Leave out**, unless you want them as people without a membership |

When you are not sure, find three people with that word and look at how your current system treats them.

## Money

- **Is a balance owed or credit?** Harbor asks. Look one person up of whom you know that they owe something.
- **Brackets and minus.** `(20.00)` and `-20.00` are the opposite of the others in the same column.
- **The price a member really pays** goes in, and not the one on the price list. If your report has both, take the one of the member.
- **Tax.** Use the price without tax if your system adds it on the bill, and with tax if it is inside the price. Be the same everywhere.
- **Every week, every two weeks, every four weeks.** Harbor bills by the month, by the year or once. Other rhythms **are not built yet**. Do not turn them into a monthly price yourself: thirteen bills a year are not twelve. A club that bills this way should wait, or change the agreement with its members first.

## Member numbers

- The number has to be the same in every file. It is the only thing that ties a member to a membership and a balance.
- `00123` and `123` are two numbers. A spreadsheet program that opens a CSV drops the zeros. Send the file as it came.
- If your system has two numbers, one inside and one on the card, use the inside one, and bring the other as the card number.

## Who pays

Look for a column called payer, billing member, responsible party or primary member. Without it Harbor takes every member as paying for their own membership, and a child of seven gets a bill.

A payer has to be in the export of people, also when they are not a member themselves.

**When several pay for one membership**, such as two parents or an employer, send a file with one row for each of them: the membership number, who pays, and an amount or a percent. Choose **Who shares a bill** for it, and **Companies** for a list of companies.

- The rows of a membership have to come to its price, to the cent. If they do not, Harbor leaves the membership out and says what is missing.
- Harbor never guesses who pays what is left. Give that payer a row too, with **What is left**.
- If nobody shares a bill, Harbor asks you to write that under the import. A club cannot switch before one of the two is there.

## The last day already billed

This is the most important column of all. It is called paid through, billed through, next billing date or valid until. Harbor bills from the day **after** it.

A **next billing date** is one day later than a billed through date. Look at one member: if your report says 1 April and March is paid, it is the next billing date. Take a day off, or ask for the other report.

Without this day Harbor cannot know what is paid, and a guess would charge somebody twice. So a membership that costs money and has no last billed day is **refused**, by name, and stays out until your export has it.

- **Nobody was ever billed for it**, such as one that starts next month: write `never` in the column.
- **It began long ago and says `never`**: the page of the import lists it by name under **Never billed**. Look the member up in your current system. If it is right, somebody with a fresh sign-in says so and signs with their name.
- **It is free**: the price is 0. The day can stay empty.
- **It has ended**: the day can stay empty. Harbor takes it as billed to its last day. What is still owed comes in with the balances.

## Classes

The class schedule goes in as files in Harbor's own format, next to your exports in the same folder: `class_types.csv`, `rooms.csv`, `coaches.csv`, `class_series.csv`, `class_sessions.csv` and `class_bookings.csv`. The [format](../import-format-v1.md) has their columns, and the [examples](../../examples/moving/README.md) have one of each.

Matching the columns of a foreign class export by hand, as you do for people, **is not built yet**. Somebody has to rename the headings, or a developer writes the files from your system's own interface.
