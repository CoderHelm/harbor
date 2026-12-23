---
menu: Billing differences
description: Every cause of a difference between your bills and Harbor's, what it usually is and what to do.
order: 40
who: Finance
also: billing proof causes differences tax rounding freeze audit auditor reconcile
---

# Billing differences

Look up what each cause of a difference means and what to do about it. When you [compare a month](07-billing.md), Harbor puts every payer whose amount is not the same to the last cent in one group, by the first cause that explains it.

| Cause | What it usually is | What to do |
| --- | --- | --- |
| **Harbor does not know these payers** | A parent or a company was missing from the export of people | Export everyone, load, compare again |
| **The amount could not be read** | A word, or two amounts in one cell | Correct the line |
| **Somebody else pays for them in Harbor** | Your list names the member and not the payer | Ask for the payer |
| **Frozen in Harbor** | A small fee while frozen, or a freeze that is over there | Look at one. A fee needs a price in Harbor |
| **Ended in Harbor** | A last bill after the end | Usually right. Explain it |
| **Started, ended or paused within the month** | Your system bills part of a month another way | Decide which way you want, and tell members if it changes |
| **Pays once a year** | The bill fell into another month | Compare the last day already billed |
| **The amounts there have tax in them** | The same share on every bill | Send the list without tax |
| **Everyone on one plan differs by the same amount** | A price that changed on one side | Find out which price the members agreed to |
| **An older debt was added there** | Last month's debt is in the bill | Explain it. Harbor keeps the debt as a balance |
| **A cent or two** | Rounding | Explain it once |
| **Billed in Harbor only** | A price of zero there, a hold, or staff who train for free | Look at each. **They would get a bill they never had** |
| **Billed there only** | A membership is missing from the export | Look at each. You would stop collecting this |
| **No common cause** | Everything else | One by one |

## Billing file format

One CSV file for one club and one month, with the member number of the payer and the amount. Harbor finds the two columns by their headings. It reads `$1,290.50` and `(45.00)`, and lists a line it cannot read.

- **One total for each payer.** If a parent has three rows, Harbor adds them up.
- **What was billed, not what was collected.** A card that was refused was still billed.
- **Memberships only.** Leave out what was sold at the desk.

Make the export of your members right after the billing run, and compare that month.

## Decide which amount is right

Your current system is not always right. A move finds members who have been billed the wrong amount for years.

1. Look at what the member agreed to.
2. If your current system is wrong, correct it there now, tell the member, and give money back if you owe it.
3. If the export is wrong, correct the export.

Never correct only Harbor. The next delivery would bring the mistake back.

## Write a reason

"Fee of 15.00 while on hold, ends with the old contract" is a reason. "OK" is not. A reason counts for everyone in the group. A reason about a plan, tax or rounding holds for other months too. The others you give again each month, because other people are in the group.

## Limitations

The comparison does not show:

- **That the cards can be charged.** The list **Can Harbor charge them?** on the same page is about that.
- **What people already owe.** That comes with the balances, and the sums are compared at every load.
- **Past years.** They stay in your old system, so keep read access.

## Records for auditors

Harbor keeps every comparison: the file name, the month, who made it, both sums, and each cause with its reason and who gave it. Payers who were excused from needing a card are listed by name.
