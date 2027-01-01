---
menu: Dates, words and money
description: How Harbor reads dates, status words, amounts, member numbers and who pays, and what usually goes wrong.
order: 30
also: columns mapping date format status balance payer paid through next billing date weekly
---

# Dates, words and money

Look up how Harbor reads dates, status words, amounts and member numbers when a [match](02-match.md) looks wrong, or when you are not sure how to answer a question.

## Dates

`04/05/2026` is the fourth of May to some and the fifth of April to others. Harbor looks at the whole column: one `23/05/2026` settles it. If none does, Harbor asks. Look one birthday up in your current system before you answer.

A date with a time is read in the time zone of the club.

## Status words

Harbor knows four states of a membership: active, frozen, not started and ended. It recognises the usual words and asks about the others.

| Your word | Choose |
| --- | --- |
| Cancelled, with a last day still ahead | **Active**. The end date does the rest |
| Cancelled, and over | **Ended** |
| Past due, collections, stopped by the desk | **Active**, and bring what they owe as a balance |
| Medical, travel, paused | **Frozen**. Bring the dates, or Harbor does not know when it ends |
| Lead, prospect, guest | **Leave these rows out**, unless you want them as people without a membership |

If you are not sure, find three people with that word and look at how your current system treats them.

## Balances and prices

- **Owed or in credit.** Harbor asks. Look up a member who you know owes something.
- **Brackets and minus.** `(20.00)` and `-20.00` are the opposite of the others in the column.
- **The price.** Take the one the member really pays, not the one on the price list.
- **Tax.** Use the price without tax if your system adds it on the bill, and with tax if it is inside the price.
- **How often.** Harbor bills by the month, by the year or once, and not every week or every four weeks. Do not turn a price for four weeks into one for a month: thirteen bills a year are not twelve. Agree on a monthly price with those members first.

## Member numbers

- The number has to be the same in every file. It ties a member to a membership and a balance.
- `00123` and `123` are two numbers. A spreadsheet program that opens a CSV drops the zeros.
- If your system has two numbers, use the one inside, and bring the one on the card as the card number.

## Who pays

Look for a column called payer, billing member, responsible party or primary member. Without it every member pays for their own membership, and a child of seven gets a bill.

A payer has to be in the export of people, also when they are not a member.

When several people pay for one membership, send a file with one row for each: the membership number, who pays, and an amount or a percent. Choose **Who shares a bill** for that file, and **Companies** for a list of companies.

- The parts have to come to the price, to the cent. If they do not, Harbor leaves the membership out and says what is missing.
- Give whoever pays what is left a row too, with **What is left**.
- If nobody shares a bill, [say so](who-pays-what.md#say-who-shares-a-bill). Harbor asks before a club can switch.

## The last day already billed

This is the most important column. It is called paid through, billed through, next billing date or valid until. Harbor bills from the day **after** it.

A **next billing date** is one day later than a billed through date. Look at one member: if the report says April 1 and March is paid, it is the next billing date. Take a day off, or ask for the other report.

A membership that costs money and has no last billed day is **refused**, because a guess would charge somebody twice.

| The membership | What to write |
| --- | --- |
| Nobody was ever billed for it, because it starts next month | `never` |
| It began long ago and nobody was ever billed | `never`. Harbor lists it under **Never billed**, and a person signs that it is right |
| It is free | A price of 0. The day may be empty |
| It has ended | The day may be empty. What is still owed comes with the balances |

## The notice a member agreed to

Two members on one plan can have signed for a different notice. If your system has it for each membership, match that column to **Notice this member agreed to, in days**. Harbor keeps it for this member.

- It is a whole number of days from 0 to 366. `30 days` is read as 30. `1 month` is refused, because a month is not always the same number of days.
- Without the column, or where it is empty, the member takes the notice of the plan on the day of the move. Under **Files** the check says how many do.
- When you publish another notice for the plan later, these members keep theirs, or get the new one if it is shorter.

## Classes

Class files need Harbor's own headings, because Harbor does not ask you to match their columns. Put `class_types.csv`, `rooms.csv`, `coaches.csv`, `class_series.csv`, `class_sessions.csv` and `class_bookings.csv` in the folder with your other exports. The [import format](../import-format-v1.md) lists the columns, and the [examples](../../examples/moving/README.md) have one of each.
