---
menu: Moving payments
order: 42
description: Bring cards, bank accounts and open balances along, so that nobody is charged twice and nobody is forgotten.
who: Whoever looks after the payments of the club
needs: A payment provider that is set up, and the members and memberships loaded
also: cards bank debit references tokens provider adyen payment methods link prove lookup first run
---

# Moving payments

How the cards, bank accounts, payment history and open balances of a club come into Harbor, so that nobody is charged twice and nobody is forgotten.

Go through the whole move with a test account of your payment provider first.

## The rule everything hangs on

**One system charges a payer at a club, for everything they pay there.** As soon as memberships or cards from another system are loaded, the old system is on record as the one that charges the club. The database then refuses to save a charge or a bill of Harbor's. That ends when somebody confirms in the club's move that the old system has stopped, and never by itself. A club that Harbor charges already stays with Harbor when files arrive.

It can be confirmed for a few members before the rest of their club. Harbor then charges those members at that club, and nobody else. If one of them also pays at another club, the old system goes on charging them there.

## Which of these are you

| | What happens to the cards |
| --- | --- |
| [**A. You keep your payment provider**](#a-you-keep-your-payment-provider) | They stay where they are. You bring the list of references, and Harbor charges the same cards |
| [**B. You change your payment provider**](#b-you-change-your-payment-provider) | The old provider sends the cards to the new one, and Harbor reads the file that comes back |
| [**C. The cards cannot be moved**](#c-the-cards-cannot-be-moved) | Each member gets a safe link to store a card again |

Many clubs are A with a few people in C.

## A. You keep your payment provider

Ask your old system for these, in any file it can write:

1. **The list of agreements**, one row for each stored card or bank account: who pays, the provider's reference for the payer, the provider's reference for the stored card, card or bank, the last four digits, the club, whether it is the usual one, and the day the payer agreed.
2. **The memberships**, with who pays, the card named on the membership if there is one, and the day it is paid through.
3. **The last billing run**: every charge with the member, the membership, the days it was for, the card, the amount and the result.
4. **What each payer owes**, open bills, freezes, free periods and prices that will change.

Send them under **Move data**. Harbor works out the columns and asks about the rest. The [format](../import-format-v1.md) has a file for each: `payment_methods.csv`, `memberships.csv`, `payments.csv`, `invoices.csv`, `balances.csv`, `freezes.csv` and `price_changes.csv`.

Then go on with [Proving it](#proving-it).

### The number is not always the provider's

Old systems often number the agreements themselves. Such a number means nothing to the provider. Harbor finds this out when it looks the cards up: the provider knows the payer and does not know the number. If the payer has exactly one stored card that fits, Harbor offers it, and you accept it for everybody at once. If there are several, somebody chooses.

If you have no reference for the payer either, ask the provider for a report of stored methods with the payer's reference, and read it under **Read a file from the provider**.

### Two merchant accounts

A stored card works only in the merchant account it was stored in. If cards and bank debits have accounts of their own, add both under **Settings**, **Billing setup**, **Payment provider**. A card that is found in the wrong one is listed as such, and is not charged.

### One card at several clubs

Somebody who is a member at two of your clubs can pay at both with the same stored card. List it once for each club in `payment_methods.csv`, with an `id` of its own. That works when both clubs collect through the same account at the provider. Harbor then treats it as one card: what stops it at one club stops it at the other, and a replaced card is up to date at both.

If the clubs turn out to collect in different accounts, the card is good only where it was stored. At the other club the member is listed under **A card is needed at this club**.

## B. You change your payment provider

Card numbers go from the old provider to the new one, and never through you or Harbor.

1. Load the people, the memberships and the old list of agreements, as in A.
2. Download **the list to send**. It has a reference for each payer and for each stored card, the last four digits, and no names, addresses or card numbers. Harbor asks you to sign in once more when your last sign in is over ten minutes ago, and the download is in **Activity**.
3. Ask the old provider to export the cards to the new one, with your list. Both have a team for this, and they exchange the file encrypted. Ask for the payer reference to be the first column of your list, and for the second column to be sent along untouched. Adyen calls these `shopperReference` and `echodata`.
4. The new provider gives you a file with its own references. Read it under **Read a file from the provider**. Harbor first shows what it would store: who was matched, who was skipped and why, and who is not in the file. A row with a number that Harbor does not know is listed as such. That says nothing about the card: the payer may not be loaded yet, or belong to another club.
5. Go on with [Proving it](#proving-it). The file says a card was brought in. Only the lookup shows that it is there.

Plan some weeks for this. Bank debits often cannot be moved this way, because the payer agreed to be charged by a named company. Ask the new provider.

## C. The cards cannot be moved

1. Choose the people, or everybody without a way to pay that works, and press **Make links**.
2. Send each link to its member yourself. A link is shown once, works for 30 days, opens the provider's own page and names the club and nobody else. Its secret part never reaches a log or the provider.
3. Follow who has used it on the same page. Make a new link for whoever lost theirs, and the old one stops working.

A card stored this way needs no proving. The provider has just said that it is there.

## Which card a membership is paid with

Harbor uses a rule, and shows for every membership which part of it decided:

1. The card named on the membership, if it still works.
2. If none is named, or the named one has ended or run out, the usual one of **whoever pays**, who may be another person.

These are never guessed. They are listed, and stop the move until somebody settles them:

- the payer has no way to pay
- the payer has some, and none is the usual one
- the old system marked several as the usual one
- the membership names a card of somebody else

## Proving it

**1. Look every card up.** Press **Look them all up**. Harbor asks the provider about each payer, at a polite speed, and charges nothing. You can stop and carry on, and a restart does not lose anything.

| Finding | What to do |
| --- | --- |
| Found and matched | Nothing |
| Expired, or expires before the next run | Send a link |
| Other last four digits | Compare with the member. It may be another person's card |
| Another reference fits | Accept the one the provider has |
| Several could be meant | Choose one |
| In another merchant account | Add that account, or send a link |
| A card is needed at this club | Send a link |
| Not allowed for subscriptions | Send a link |
| Not found | Send a link |
| No reference for the payer | Ask the provider for a report |

Download the list, correct it in the old system, bring it in again, and look up only the ones that were open.

**2. Hold it against what really happened.** Harbor works out the month of the old system's last run, membership by membership, and compares who was charged, how much, and with which card. A difference is explained when Harbor knows why: the card was changed since, a free period, a freeze, credit that was used, a payment at the desk or on joining, or days paid ahead. Every other difference is listed by person:

| Difference | What it would mean |
| --- | --- |
| Charged there and not here | A payment you would miss |
| Charged here and not there | A member who might pay too much |
| Another amount | A price, a discount or a tax that did not come over |
| Another card | The member might be surprised, or the charge might fail |
| Charged twice there | The old system took it twice. Give one back before the move |

One payer may rightly have several charges in a month. Harbor therefore looks for doubles by membership and days, and not by counting a person's charges.

**3. Look at what is left.** The page says what still stands in the way. Fix it, or take it on: somebody with the right to refund accepts each person by name, with a reason, and that is kept in the activity log. There is no button for all at once. It counts for one move. If the club or the group goes back to the old system and moves again later, everything is asked again.

## Watching the old system

Point the provider's notices at Harbor as well as at the old system. Harbor then shows the payments, refunds and failures of the old system as they happen, marked as made there. They change nothing in Harbor. The payer is looked for at every club with the same merchant account. A payment that fits nobody, or several people, is listed and left alone.

**Before the switch, the notices have to say enough.** They are how Harbor finds out that the old system charged somebody after all. The page counts what those of the last 31 days left out:

| A notice that does not say | What happens after the switch |
| --- | --- |
| who paid | Harbor cannot tell whom the old system charged. Nobody is held back or listed, and somebody can pay twice |
| how it was paid | Harbor takes it for a charge of the old system and holds the payer back until a person decides. That can be half a club on the first day |

At Adyen these are settings of the standard webhook, and a club has to turn them on: in the Customer Area under **Developers**, **Webhooks**, edit the webhook, and under **Additional Settings** tick **Include Shopper Details** (who paid), **Include Shopper Interaction** (how) and **Include the originalReference for CHARGEBACK_REVERSED webhook events** (which payment a returned dispute was about). Do it at least one billing day before the switch.

**Payments do not move while something is missing:** the newest notice leaves one of the two out, no notice about the old system came in the last 31 days, or your provider is Stripe, where Harbor does not recognize payments of another system. This goes for a whole club and for people who move first. Moving only the classes, or a rehearsal, is not held up.

- **Turn the settings on.** Harbor sees it in the next notice and lets the payments move.
- **Or take it on by name,** if the provider can send its notices to only one place, for example. You then take on this: Harbor will not notice when the old system charges somebody too. Compare the payouts of both every day for the first month. If you take it on for people who move first, it counts for that group only. The next group and the rest of the club are asked again. Your name, your reason and the time are kept, and the club stays under **Billing**, **Unpaid**, **To decide**, until you say how you know that the old system charges nobody any more.

## The day of the switch

Choose a day right after a run of the old system, never the middle of one.

1. **Stop the old system's billing.** Take out its next run, its automatic retries and its payment links. This is the one step Harbor cannot check for you.
2. Bring in the last files, look up what changed, and compare the last run once more. They have to be made after the old system's last run, because their last billed day decides where Harbor begins.
3. Switch in the club's move. Harbor now runs the club, and still charges nobody.
4. Go through the bills that fell due since the last import, and say for each who billed it. What the old system billed, Harbor never bills again. What it did not, Harbor bills from the first of those days.
5. **Confirm that the old system bills none of the payers on the list any more.** Harbor refuses while anything under [Look at what is left](#proving-it) is neither fixed nor taken on by name. It charges from the day you confirm, as the calendar at the club has it. Here you also choose whether Harbor bills the club by itself after the first run.
6. Work out the first run. Each membership is billed from the day after it is paid through, so a run in the middle of a month charges only what is not paid yet.
7. Somebody else approves the first run. Compare it with the old system's last one on the same page.
8. **Charge a few first.** The first run in which somebody has to pay always starts with a small group you choose. When your old system has billed the whole month already, that is the run of the next month. Look at them in Harbor and at the provider.
9. Press **Go on** for the rest. **Stop** works at any time: charges on their way finish, and no new ones begin.

If some members come early, everyone who pays a part for them has to come along. Until they have, Harbor refuses to add them as a payer. Do the same steps for these members alone. Only what is open about them counts then, and their first run also starts with a small group.

A lost connection, a restart, a second press or two people at once do not charge anybody twice. The days a membership was billed for are kept once, whichever system billed them, and the database refuses a day it already has.

## The day after

Open the run and look at the check. Every membership is in one of three lists: charged once, excused for a named reason, or to look at. Whoever the old system still charges is in the last one, under that reason. Where somebody else pays a part and the old system still charges that person or company, it says who, and what the days cost. Work through the last one. It has to be empty, or explained, before you call the move done.

**If the old system charges somebody after all**, Harbor hears of it from the provider's notice, when the notices come here and the payer's reference is known. Harbor then charges this payer nothing by itself, and lists them at once under **Billing**, **Unpaid**, **To decide**, as **Charged by the old system too**. The same goes for a payment made shortly before the switch that is in none of your files. For each one:

- **Harbor has not charged them:** say which days it paid for, and Harbor never bills those. If it was for something else, say so, and Harbor goes on as usual.
- **Both have charged them:** give one of the two back, here or in the old system.
- **It can be for several clubs:** somebody can pay at two of your clubs, and the notice does not say for which one it was. It is on the list once, with the clubs it may be for, and Harbor charges that person at none of them by itself. Say which one it was, and Harbor goes on at the others at once.

**If a file says that days are paid** which Harbor has not billed, for example because the old system's last file came after you confirmed, Harbor does not bill those days. The payer is left out of the billing run and stands there under **Waits for an answer**. Say who is right, with a reason, under **Billing**, **Unpaid**, **To decide**, or on the page of the import:

- **The files are right:** Harbor never bills those days.
- **Harbor is right:** Harbor bills them, and the payer goes on in the run that left them out.

The same file can also change the price, or something else of the membership. Both stand together at the member, and each has an answer of its own. A yes to the new price does not say that the days are paid, and an answer about the days is no yes to the price. To bill the days with the new price, say yes to it on the import first and send the files again. Or tick that Harbor bills them at the price it has now. The window names the days and the price, and a yes to the new price then counts for the days after them.

If Harbor has billed the same days already, they are on this list as well, because they may be paid twice. Harbor gives nothing back by itself. Reading the same file again does not ask twice, and a file whose last billed day is earlier than Harbor's asks nothing: Harbor has simply billed since. Only a month that stands under **Months not billed**, or that Harbor finds later, is asked about then too.

Harbor can only hold back what it has heard of in time. When both charge in the same minutes, the payer has paid twice, and is on this list.

**If the old system billed a part of a month** and somebody pays a fixed amount of that membership, Harbor asks how much of the amount was on that bill. Until you say so, Harbor bills nobody for the rest of that membership. Everyone else is billed.

1. Open **Billing**, then **Months not billed**. The members are under **Billed in part before Harbor**.
2. Open a member and enter what the old system billed of the amount. Count it whether it is paid or not, and leave out what was given back. Enter 0 if it billed nothing of it. An amount that is filled in comes from your files, so check it.
3. Look at who pays what, say how you know, and press **Bill the rest**. Each payer gets an invoice, and no one is charged at that moment.

## Going back

1. Press **Go back** in the club's move and say why. From then on Harbor charges none of them. It refuses while a charge has no answer yet, since the old system might take the same money again.
2. Download **what Harbor billed**. It has the old number of each member, the days, the amounts and what became of each. A bill you gave up says **written off**, with what was paid on it, so do not enter it as paid.
3. Move the paid through dates in the old system by that list **before** you switch its billing on.

Try this once with the test club.

## History, and what people owe

- **Past payments and bills are only for reading.** They never change a balance. What a payer owes comes from `balances.csv` and nothing else.
- **They are held against each other.** If the open bills of a payer do not add up to their balance, the payer is listed, because one of the two is wrong.
- **Parts that are due later are not late.** An installment agreed in the old system is one row in `invoices.csv` with its own day, and counts as late from that day.
- **An old payment can be refunded from Harbor** once Harbor charges its payer, if the provider's reference of the payment came along. Before that, refund it in the old system, so that both know.
- **Steps that chase a debt start over.** Harbor does not take over at which reminder somebody was.
- **Open disputes** come with their payment. Harbor follows them once it charges the payer.

## Dates

A paid through date is a day at the club. Harbor reads `2030-01-31`, and also a time that stands for the start or the end of a day in the club's time zone. Any other time, such as the middle of the afternoon, is refused and named, because it could be the day before or after.

## Who may do it

Looking takes `billing.read`, or `accounts.read` for the payments of one member, and proving, links and saying what a payment was for take `billing.write`. Taking on a risk by name, settling it later and deciding about a payment take `billing.refund`. All of it counts only at the clubs a person has it for, so somebody who moves one club sees nothing of the others.

Bringing in the tokens of stored cards, pointing a card at another token, taking on a risk, letting a payment page go and settling what the old system took also ask for a new sign in when the last one is older than ten minutes. An API key can do none of these, whatever it was given: Harbor answers with `403`. A key can still look, start proving, and read a file of the provider without saving it.

## What to enter by hand

- A pack of visits that is bought again when it is used up comes over with the visits that are left. Sell the next one in Harbor. One that renews by date comes over as a membership.
- Open bills sent to a company rather than a person.
- What is left on gift cards.
