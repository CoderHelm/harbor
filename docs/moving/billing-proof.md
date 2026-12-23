# Proving the billing

For finance. How to show that Harbor would have billed the same people the same amounts, and what to do about each difference.

## What is compared

You give Harbor a list of what your current system billed in a month: one column that names the payer, and one with the amount. Harbor works out the same month from the memberships, prices, freezes, starts and ends it holds, and puts the two side by side. **It bills nobody**, and writes nothing on any account.

- **By payer, and not by member.** A parent who pays for three children is one line. If your list has three rows for the parent, Harbor adds them up.
- **What was billed, and not what was collected.** A card that was refused was still billed.
- **To the last cent.** A payer is the same, or is listed.
- **What was sold at the desk is left out.** Ask for the billing of memberships only.

## The list to send

| Needed | Also called |
| --- | --- |
| The payer's member number | payer, member number, member id, customer id, email |
| The amount | amount, total, billed, charge, price |

One CSV file for one club and one month. Harbor finds the two columns by their headings, and says which ones it used. If it took the wrong ones, name them yourself. Amounts like `$1,290.50` and `(45.00)` are read. A word such as `free` is not, and the line is listed.

## The causes

Harbor puts every difference in exactly one group. The first cause that explains it wins.

| Cause | What it usually is | What to do |
| --- | --- | --- |
| **Harbor does not know these payers** | A parent or a company was missing from the export of people | Export everyone, load, compare again |
| **The amount could not be read** | A word, or two amounts in one cell | Correct the line |
| **Somebody else pays for them in Harbor** | Your list names the member and not the payer | Ask for the payer. If the list is right, the payer in the export is wrong |
| **Frozen in Harbor** | A small fee while frozen, or a freeze that is over there | Look at one. A fee is a price of its own, and needs one in Harbor |
| **Ended in Harbor** | A last bill after the end | Usually right. Explain it |
| **Started, ended or paused within the month** | Your system bills part of a month another way | Decide which way you want from now on, and tell members if it changes |
| **Pays once a year** | The bill fell into another month | Compare the last day already billed |
| **The amounts there have tax in them** | The same share on every bill | Send the list without tax |
| **Everyone on one plan differs by the same amount** | A price that changed on one side, or a fee inside the price | Find out which price is agreed with the members. That one is right |
| **An older debt was added there** | The bill there has last month's debt in it | Explain it. Harbor keeps the debt as a balance, and does not bill it twice |
| **A cent or two** | Rounding | Explain it once |
| **Billed in Harbor only** | A price of zero there, a hold, or staff who train for free | The most dangerous one. **These members would get a bill they never had.** Look at each |
| **Billed there only** | A membership is missing from the export | Money you would stop collecting. Look at each |
| **No common cause** | Everything else | One by one |

## Which side is right?

Not always your current system. A move finds members who have been billed the wrong amount for years. Decide with the agreement in your hand:

1. What did the member agree to?
2. If the current system is wrong, correct it there now, tell the member, and give money back if you owe it.
3. If the export is wrong, correct the export.
4. Never correct only Harbor. The next delivery would bring the mistake back.

## Explaining a cause

A reason is for people who read it in a year: "Fee of 15.00 while on hold, ends with the old contract" is one. "OK" is not. It counts for everybody in the group. A reason about a plan, the tax or rounding holds for other months too. The other groups have other people in them each month, so you look at them each month.

A reason is not a correction. If you explain away 200 members who would be billed 4.00 more, they will be billed 4.00 more.

## Two months in a row

The second month is what makes it a proof. In it a freeze ends, somebody turns eighteen, a price goes up, a yearly bill falls due. If your club has a month in which much changes, such as January or September, prove that one.

The newest month needs the newest data. Send an export from **right after** the billing run, and compare that.

## What this does not prove

- **That the cards work.** That is [another proof](payments.md#proving-it), made with the payment provider, payer by payer. Both are needed.
- **What people already owe.** That comes with the balances, and the sums are compared at every load.
- **Tax returns, and the accounts of past years.** They stay in your old system. Keep read access.

## For the auditors

Every comparison is kept with the file name, the month, who made it, both sums, the number of payers that were the same, and each cause with its reason and the name of whoever gave it. Payers who were excused from needing a card are listed by name in the same way. The activity log has all of it, and it can be exported.
