# 10. Billing

How Harbor bills members, takes payments and proves that the money adds up.

> **The Stripe adapter has not been tried with a real Stripe account.** It is written from Stripe's public documentation and tested against replies made up from it. Do not charge a member with it before you have tried it with a test account of your own. The pretend provider is what every test and the demo use.

## What always holds

| Promise | What keeps it |
| --- | --- |
| A ledger transaction comes to zero | The database refuses to save one that does not |
| Nothing in the ledger is changed or deleted | The database refuses, and Harbor's own sign in has no right to try |
| No day of a membership is billed twice | `billed_days` refuses days that meet any already there, whoever billed them, and an invoice line for some days can only be saved together with them |
| A change to billed days is settled once | A correction begins at everything billed for those days so far. The database holds the days, adds it up and refuses one that begins anywhere else |
| Invoice numbers have no gaps, for each club | The number is given while the invoice is saved, and the club's counter is held until then |
| A payment is charged once | It is saved with an id of its own before the provider is asked, and that id is the key the provider knows it by |
| No more is given back than was taken | The database adds up the refunds of a payment before it saves one |
| A card number never reaches Harbor | The card is typed into the provider's own page. Harbor keeps the provider's reference |
| A card that was removed is not charged again | It cannot be the default, no charge or retry picks it, it is not exported and an import leaves it removed |

## The ledger

Every amount is a whole number in the smallest unit of its currency. Debits are above zero and credits below. A balance is always the sum of its lines and is never stored.

The accounts are rows. A club can rename one, give it the number it has in the accounting system, and add income accounts. Which account a plan's income goes to, and how the plan is taxed, is set for each plan at each club. Tax categories and their rates are rows too, and a rate has a first day, so a new one is entered before it begins.

| When | Debit | Credit |
| --- | --- | --- |
| An invoice is issued | `receivable` | `income`, or the account of the line, and `tax` |
| A card or bank payment is taken | `clearing` | `receivable`, and `credit` for what is paid ahead |
| Cash or a check is taken | `undeposited` | `receivable`, `credit` |
| A payout reaches the bank | `bank`, `fees` | `clearing` |
| Cash and checks are deposited | `bank` | `undeposited` |
| A refund is given | `receivable`, `credit` | `clearing`, `undeposited` or `bank` |
| A credit note is issued | the account of the line, `tax` | `receivable`, or `credit` when it was paid |
| Billed days cost less now, and no bill is left to take it off | the account of the line, `tax` | `credit` |
| Credit is given as goodwill | `goodwill` | `credit` |
| A gift card is used | `gift_cards` | `receivable`, `credit` |
| A debt is given up | `write_offs` | `receivable` |
| A payment is disputed | `disputes` | `clearing` |

**Billing** then **Settings** shows each account with its balance. The journal by account and day can be taken out as CSV, from the screen or `GET /v1/billing/journal.csv`.

## Who pays

An account belongs to one person or one company, at one club. A membership has one payer, and others can pay a part of it in one of two ways:

- **An agreement with a company** pays a percentage of the plan for the people who qualify. It is set on the membership, with a first and a last day, and counts by the day.
- **A shared bill** is for what an agreement cannot say: another person pays a percentage or whatever the others leave, or a person or a company pays a fixed amount of each bill. The one that holds on the first day of the bill counts for all of it.

The database refuses both on the same day of a membership. Each payer gets an invoice of their own, and the parts always come to the whole. A fixed amount is taken from the plan and not from extras. The price of leaving early stays with the membership's own payer.

Shared bills are set on the page **Who pays** of a membership, `/billing/share/{membership}`, or with `/v1/billing/splits`:

- What each one pays on the next bills is worked out by the billing run itself, in a transaction that is rolled back, and shown before anything is saved. `POST /v1/billing/splits/preview` gives the same.
- Parts that come to more than the price of a coming bill are refused with the day and both sums. Shares that come to more than 100 percent on any day are refused as well, also by the database. So are two people who both pay the rest, and a part between two bills that nobody would ever be asked for.
- A day that Harbor has billed keeps its payers. A part can begin, change or end only after it. When the terms change, the old part ends the day before and a new one begins. A part that was never billed can be taken away.
- Whoever pays the rest is always counted last, whenever the others were added.
- A payer from another club gets an account at the club of the membership, and is found only by somebody who may see both.
- Each change is kept with the name of whoever made it, and what it was before.

There is one list of companies. What their bills say and where they go is `PUT /v1/companies/{id}/billing`, and what they owe is `GET /v1/billing/companies`.

An account is charged at once, or is sent an invoice with a number of days to pay. What is left on an invoice can be paid in parts, each charged on its day.

## What is owed

What a membership costs is worked out in one place, `harbor_core::membership`, from its prices, freezes, free days, extras and changes. The desk, the preview, the run and the check all ask it. `owed.rs` adds what was billed already.

- A month is billed for its days. A year is billed whole when it begins, and something paid once on its first day. Part of a month is always counted by the day.
- The plan and each extra have their own billed days in `billed_days`, and the database refuses a day it has already.
- Something owed once, such as the price of leaving early, has no days. Its record is the invoice line: `once_key` is `once:` and the id of the change that led to it, and no two lines can have the same one.
- A fee for a late cancel or a no show is on the next bill of whoever pays for the membership the person came with, whatever month the class was in. Somebody without a membership gets a bill of their own, and a company never pays the fee of its staff. Its record is the invoice line too, with `booking:` and the id of the booking. The club chooses the income account and the tax.
- Staff can let such a fee go with a reason, `POST /v1/bookings/{id}/waive-fee`. When it was billed already, a credit note takes exactly that line and its tax off, once.
- A fee from before Harbor began to charge for a club or a person is never billed by itself, nor one of a payer whom another system charges again. This goes by the moment it happened, also on the day itself, while dues go by the day. `platform.may_charge_for` says so and `platform.why_not_charged` says why. These stay listed with the reason until somebody bills them once, `POST /v1/bookings/{id}/bill-fee` with a yes that the other system did not charge them, or lets them go.
- A run looks one month back for days nobody was billed for. Anything older is shown to a person and not billed.
- Days that were billed stay billed. If a change makes them cost something else afterwards, the next run bills the difference, as the next section says.

### When billed days cost something else

A member freezes in a month that was paid, changes the plan, leaves early, or a price was wrong. The next run settles it by itself:

    correction = what the days cost now - what was billed for them - corrections made before

- It is a line of its own on the next bill, in both directions, with the days and the reason: `One Club, Dec 22 to 31, frozen`. The preview shows every one of them and their sums before anything is taken, and the desk names the sum before a change is saved.
- It is taxed with the rates the days were billed with, and goes to the same accounts and the same payers.
- A bill never goes below zero. When a correction would do that, or no bill is left, the money becomes account credit with a credit note. Credit pays the next bills. When nothing more is billed because the membership ended, the check lists the payer under `credit_left`, so that a person gives it back.
- A second change afterwards settles only what is new.
- A year billed whole is one stretch of days. When a yearly membership ends in the middle, the rest of the year is given back.

A person decides, and Harbor corrects nothing, when:

| Reason | What it is |
| --- | --- |
| `credit_unclear` | Somebody gave this payer credit after the days were billed, and Harbor cannot tell whether it was for them. Say what it was for with `POST /v1/billing/credits/{id}`, or when giving the credit. What was given for the days counts, so nobody gets it twice |
| `payment_open` | The payment for the days is disputed, was taken back, or has no answer yet. They are corrected once that is settled |
| `other_club` | The membership has moved to another club since |

Harbor corrects only days it has billed itself. When a club goes back to its old system, all that Harbor billed until then keeps the payer, the price and the parts it was billed with, also when the club switches again. The view `billing.days_to_settle` leaves those days out. Changes to days that another system billed are listed as `old_days`, and somebody settles them there.

## The billing run

1. **Look.** Harbor works out the month for every payer and saves the result without billing anyone. The page gives the total, why it is not what it was last month, and the payers somebody should look at first: no way to pay, an expired card, days that were never billed, an amount far above the others.
2. **Start.** Each payer is billed exactly what was shown. A membership that changed since is set aside with a note and is not billed, and the payer's other memberships are.
3. **Watch or pause.** A pause lets the charges on their way finish and begins no new ones. Going on picks up whoever is left.

A payer's invoice, its ledger lines and how far the membership is billed are saved together. The charge follows with a record of its own. So a run that is cut off anywhere leaves each payer either billed or not, and starting again finishes the work. The tests stop a run at every single step, start it again, and compare what the provider took with what Harbor recorded.

**Approval.** A club can ask that somebody else approves each run, and one run can be held for approval on its own. Whoever worked it out cannot approve it, and the database refuses to start it without.

**A few first.** Start with a number of payers, or with chosen ones. They are billed and charged, and then the run pauses so that you can look at the result before anybody else is billed.

**The check at the end.** Harbor goes through every membership that runs in the month and puts each in one of three lists: billed, excused for a named reason (frozen, free, paid ahead, billed before by another system), or to look at (not billed, not paid, no answer from the provider, paid too much, or billed days that a person has to decide on). It counts the days from the memberships and not from what the run worked out. Members whose freeze has nothing that ends it are named as well, because nobody pays until somebody looks. So are the corrections the next run will make, credit that is left for somebody who has no more bills, changes to days that another system billed, and fees for late cancels and no shows that are on no bill or are to be given back. The run keeps how many are left to look at. `GET /v1/billing/runs/{id}/check`.

Payers who share a membership are billed in one step, so there is never one half of a shared bill.

### Days that were billed before

When a club moves in the middle of a month, the periods its old system billed are recorded with that system's name and its bill number. They take part in the same rule as Harbor's own, so Harbor starts on the first day after them, and recording a day that Harbor has billed is refused. A credit note does not free the days again. Change the membership, and the next run bills the difference.

### Proving a move

A run made to compare works out a month as if Harbor had billed all along, and can never be started. Give it the other system's file with a payer and an amount on each row, and it lists every payer who is only here, only there or different, the largest difference first, with what Harbor counted. `POST /v1/billing/runs/{id}/comparisons`.

## Payments

| State | What it means |
| --- | --- |
| `sent` | Saved, and the provider is being asked |
| `unknown` | The provider was asked and no answer came. Harbor asks what became of it, and does not charge again |
| `pending` | On its way, as a bank payment is for some days |
| `paid` | Taken, and in the ledger |
| `declined` | The bank said no |
| `missed` | The provider never had it, and nothing was taken |

A provider remembers a charge's key only for some days. A charge or refund older than 20 hours is therefore only ever looked up, and never sent again.

If a provider takes another amount than it was asked for, Harbor records what was really taken and marks the payment for somebody to look at.

**Who may be charged** is asked of the database, `platform.may_charge(club, person)`, when a charge is saved and again right before it is sent, also when it is a second try. Every charge goes through `payments::send`, which asks. One that may no longer be sent is recorded as `missed`, nothing is taken, and no debt is opened for it. A billing run holds such payers back and lists them.

**Notices** from the provider arrive at `/v1/payments/notices/{account}`. The signature is checked before anything is read. The same notice twice counts once, and they may come in any order: a dispute that arrives before its payment waits for it. A notice about a payment Harbor did not make is noted and changes nothing. Each account with the pretend provider has a random key of its own for its notices. It is made with the account, and no screen, answer or export shows it.

### On AWS

The functions that reach the database have no way out to the internet. A question for a provider is a small file under `payments/asks/`. A function outside the network, which is the only one that may read the provider's keys, asks it and leaves the answer as a file that starts the worker. It cannot reach the database.

### In the demo

A copy of [the public demo](../demo.md#what-billing-does-in-a-demo) has only the pretend provider. Its questions are answered inside the program and none is written to `payments/asks/`. On AWS a demo is made without the function that calls providers and without the secret for their keys.

### Switching a provider on

1. Put the keys in the secret whose name begins with `harbor-<name>-payments`, in AWS Secrets Manager. The names on the left are yours to choose:

   ```json
   { "harbour": { "api_key": "...", "notice_secret": "..." } }
   ```

   On your own machine, put the same in a file and name it in `HARBOR_PAYMENT_KEYS`.
2. In **Billing**, **Settings**, add the provider and type the name you chose. Harbor never asks for the key itself.
3. Tell the provider to send its notices to `https://<your address>/v1/payments/notices/<account id>`. The settings page shows the whole address.

Cards and bank debits can go through one account or two.

When the usual way to pay is removed and others are stored, the person removing it says which one is used from then on, or none. Harbor never picks one by itself. Somebody with none chosen is listed under "no way to pay" from that moment, not only when a run is worked out.

### Writing an adapter

An adapter is one file in `crates/harbor-server/src/billing/provider` that answers the questions in the `Provider` trait: charge, what became of a charge, refund, what became of a refund, a page to store a way to pay, payouts, and reading a notice. An answer that is not a clear yes or no is `Unknown`. The pretend provider next to it can fail in every way, and shows what each answer leads to.

## When somebody owes

A payment that is turned down opens a debt at once. Any other bill opens one after the club's days of grace. The steps that follow are rows the club can change: after how many days to try again, to say that a message is due, to block, or to hand it to a person. A new club starts with these:

| Days | Step |
| --- | --- |
| 0 | Message `payment_failed` |
| 3, 7 | Try again |
| 8 | Message `still_owed` |
| 14 | Block |
| 21 | Hand it to a person |

- Each step is taken once. A card that was reported stolen is not tried again, and nothing is tried without a way to pay. The page then says to ask for a card.
- A promise to pay holds the steps back until its day has passed.
- Paying ends the debt and lifts the block at once.
- A debt is written off only when somebody other than the person who asked approves it.
- **Who owes is one number.** Today, Members and Owed count the same people: everybody with an account that has something unpaid, at the club it is owed to. What is not due yet counts too, and account credit does not, because it pays what is owed as soon as it is given. Somebody who owes at two clubs is one person with two lines. Companies are counted beside the people.
- Owed also lists whoever is not being collected from yet, and says why: the day it is due, a payment on its way, a billing run that is not finished, the day the steps begin, or that Harbor may not charge them. The other views, such as Refused, hold only what is being collected.
- An unpaid bill is not added to the next billing run. The steps collect it.
- Harbor does not send the messages yet. It writes the event `debt.message_due`, for a rule on the event bus to act on.

## Refunds

One action, for all or a part of a payment, with a reason. The person also owes that much less, unless it is said that they still owe it. Staff without `billing.refund` can give back up to the club's limit on each payment.

## Matching with the bank

Each night Harbor asks the provider for its payouts and matches every line with a payment, a refund or a dispute. Whatever it cannot place is listed with the reason and held apart in the ledger until somebody says what it was. Cash, checks and wires are matched by hand: a deposit is made of payments, or waits until it is known whose money it is.

A card or bank payment that no payout has named is listed once it has waited longer than usual at this club. Usual is what nineteen of twenty payments took, in the ninety days up to the provider's last payout, and never less than a day. Before a payout report has named a payment, Harbor cannot know, and the page says so. Payments from before the first report are left out. The list only shows: nobody owes anything because of it.

## Permissions

| Permission | Allows |
| --- | --- |
| `billing.read` | Seeing invoices, payments, runs, debts and the journal |
| `billing.write` | Billing, charging, taking payments, small refunds, matching |
| `billing.refund` | Refunds and credit above the club's limit, and approving a write off or a run. A key gives back only with this one, and only up to the limit |
| `settings.manage` | Changing accounts, tax, debt steps and providers. The provider only by a person |

Approving, starting or resuming a run, a write off, the provider, who pays which part of a membership, and anything above the limit take a person, and ask for a sign in from the last ten minutes. What Harbor does by itself, such as the parts and debts that are due today, is no key and asks nobody.

## Events

`billing_run.approved`, `billing_run.started`, `billing_run.first_done`, `billing_run.finished`, `invoice.issued`, `credit_note.issued`, `credit.explained`, `payment.paid`, `payment.declined`, `payment.refunded`, `refund.failed`, `dispute.open`, `dispute.won`, `dispute.lost`, `debt.opened`, `debt.message_due`, `debt.needs_a_person`, `debt.settled`, `account.blocked`, `account.unblocked`, `payout.arrived` and others by the same pattern. They carry ids and no names or amounts.

## Not here yet

- The price of leaving early is not a day. When it was billed and is called off afterwards, a person gives it back.
- The import and export files hold balances and stored ways to pay. They do not hold invoices, payments, shared bills, companies, gift cards or credit given in Harbor.
- Tax is worked out from the club's own rates. There is no link to a tax service.
- Nobody has run a real club's month on it.
