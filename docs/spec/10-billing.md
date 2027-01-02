# 10. Billing

How Harbor bills members, takes payments and proves that the money adds up.

## Guarantees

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
| Something is sold at the desk | `undeposited`, or `receivable` when it goes on an account | `desk_sales`, `tax` |
| A drawer is counted and does not agree | `undeposited`, `drawer_difference` | the same two, by which way it is off |
| A payout reaches the bank | `bank`, `fees` | `clearing` |
| Cash and checks are deposited | `bank` | `undeposited` |
| A refund is given | `receivable`, `credit` | `clearing`, `undeposited` or `bank` |
| A credit note is issued | the account of the line, `tax` | `receivable`, or `credit` when it was paid |
| Billed days cost less now, and no bill is left to take it off | the account of the line, `tax` | `credit` |
| Credit is given as goodwill | `goodwill` | `credit` |
| A gift card is used | `gift_cards` | `receivable`, `credit` |
| A debt is given up | `write_offs` | `receivable` |
| A credit note takes off what was written off | the account of the line, `tax` | `write_offs` |
| A payment is disputed | `disputes` | `clearing` |

Cash taken at a desk stays with its drawer. Once the drawer is counted, **Matching** lists it as one sum to bring to the bank, with checks and wires from sales beside it. Cash given back for a payment, also from the billing screens, comes out of the drawer that is open at the desk that took it. Without an open drawer there the refund is refused.

**Billing** then **Settings** shows each account with its balance. The journal by account and day can be taken out as CSV, from the screen or `GET /v1/billing/journal.csv`.

## Payers

An account belongs to one person or one company, at one club. A membership has one payer, and others can pay a part of it in one of two ways:

- **An agreement with a company** pays a percentage of the plan for the people who qualify. It is set on the membership, with a first and a last day, and counts by the day.
- **A shared bill** is for what an agreement cannot say: another person pays a percentage or whatever the others leave, or a person or a company pays a fixed amount a month. The one that holds on the first day of the bill counts for all of it.

The database refuses both on the same day of a membership. Each payer gets an invoice of their own, and the parts always come to the whole. A fixed amount is taken from the plan and not from extras. It counts once for a membership and month, or once a year for a plan paid by the year, however many bills that month or year comes in. A year and a month are two periods, also when they meet in one calendar month. With a fixed 50.00, someone who goes from paying by the month to paying by the year on the 10th leaves the other payer 50.00 for the days before and 50.00 for the year. When a year ends on January 15 and goes on by the month, the rest of January has its own 50.00. Only a year and a month that begin on the same day share one amount. A year that was billed whole stays one bill with one amount, also when a change of plan gives some of its days another price. A later bill takes what is left of it, and what was given back because days were corrected can be taken again. A credit note by a person or a debt written off gives none of it back: the amount stays taken for that month. The parts of a bill already made stay as they are while its days cost the same. When months that were billed one by one turn out to be part of a year, for example because a change of plan is undone, their bills stay as they are, the rest of the year takes nothing above the fixed amount, and the check after the run lists the membership under `fixed_above` until a person has put it right. The price of leaving early stays with the membership's own payer.

Shared bills are set on the page **Who pays** of a membership, `/billing/share/{membership}`, or with `/v1/billing/splits`:

- What each one pays on the next bills is worked out by the billing run itself, in a transaction that is rolled back, and shown before anything is saved. `POST /v1/billing/splits/preview` gives the same.
- Parts that come to more than the price of a coming bill are refused with the day and both sums. Shares that come to more than 100 percent on any day are refused as well, also by the database. So are two people who both pay the rest, and a part between two bills that nobody would ever be asked for.
- A day that Harbor has billed keeps its payers. A part can begin, change or end only after it. When the terms change, the old part ends the day before and a new one begins. A part that was never billed can be taken away.
- Whoever pays the rest is always counted last, whenever the others were added.
- A payer from another club gets an account at the club of the membership, and is found only by somebody who may see both.
- When a membership moves to another club, each part is billed by the new club, on the payer's own account there. The account is made with the first bill if there is none. No card or bank account is copied, because the permission a payer gave names one club. Without a way to pay there the bill stays open. Bills the old club made stay on the accounts they are on, with the money paid for them. A fixed amount is counted by payer, so it counts once for a month that two clubs bill. While a fixed amount in another currency still runs, the move is refused. An import lists such a row as refused and loads the rest, unless the files send that part again with the new currency beside its amount.
- Each change is kept with the name of whoever made it, and what it was before.

There is one list of companies. What their bills say and where they go is `PUT /v1/companies/{id}/billing`, and what they owe is `GET /v1/billing/companies`.

While only some people of a club are charged by Harbor, nobody whom the other system still charges can become a payer of theirs: not with a part, not by an agreement, not as the new payer, and not on a later day either. Harbor could bill nobody for that membership. The refusal says who is still charged there, and to bring them first. A company comes only with the whole club.

An account is charged at once, or is sent an invoice with a number of days to pay. What is left on an invoice can be paid in parts, each charged on its day.

## Amounts owed

What a membership costs is worked out in one place, `harbor_core::membership`, from its prices, freezes, free days, extras and changes. The desk, the preview, the run and the check all ask it. `owed.rs` adds what was billed already.

- A month is billed for its days. A year is billed whole when it begins, and something paid once on its first day. Part of a month is always counted by the day. The price up to a day is rounded down to whole cents, and some days cost what it is at the last of them less what it was the day before the first. 31 of the 366 days of a year at 1,200.00 cost 101.63, and however a month or year is cut, its parts add up to the price.
- The plan and each extra have their own billed days in `billed_days`, and the database refuses a day it has already.
- Something owed once, such as the price of leaving early, has no days. Its record is the invoice line: `once_key` is `once:` and the id of the change that led to it, and no two lines can have the same one.
- A fee for a late cancel or a no show is on the next bill of whoever pays for the membership the person came with, whatever month the class was in. Somebody without a membership gets a bill of their own, and a company never pays the fee of its staff. Its record is the invoice line too, with `booking:` and the id of the booking. The club chooses the income account and the tax.
- Staff can let such a fee go with a reason, `POST /v1/bookings/{id}/waive-fee`. When it was billed already, a credit note takes exactly that line and its tax off, once. While the payment for that bill is disputed or on its way back, the fee is let go and stays listed with the reason until somebody gives it back.
- A fee from before Harbor began to charge for a club or a person is never billed by itself, nor one of a payer whom another system charges again. This goes by the moment it happened, also on the day itself, while dues go by the day. `platform.may_charge_for` says so and `platform.why_not_charged` says why. These stay listed with the reason until somebody bills them once, `POST /v1/bookings/{id}/bill-fee` with a yes that the other system did not charge them, or lets them go.
- A run looks one month back for days nobody was billed for. Older ones wait under **Months not billed**, as the section after the billing run says.
- Days that were billed stay billed. If a change makes them cost something else afterwards, the next run bills the difference, as the next section says.

### Corrections to billed days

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

A file of an import corrects no price. A new price in it holds from the first day that Harbor has not billed, and the days before keep the price they were billed at. That old price stays with the membership, so a freeze or another change somebody makes later for those days is worked out from it. [Moving your data](05-moving-your-data.md) says what the import asks.

## The billing run

Each club chooses whether Harbor bills it by itself. Where it does, nobody starts a run in an ordinary month.

### By itself

A club has a billing day, from the 1st to the 28th, and an hour, both on its own clock. To begin with that is the 1st at 6:00 AM, and the run bills the month it lies in.

1. **Three days before**, Harbor works the month out, so that anybody can look at it. Nobody is billed. Where the club sends messages about upcoming payments, members get them now, with the amount and the billing day. Whoever waits for a person's answer gets none. If the billing day is moved forward after that, the run still waits for the day they were told.
2. **At the hour**, it works the month out once more, checks the sum, and bills and charges.
3. **Afterwards**, whoever was set aside stays under **Needs attention**. Harbor looks at them once a day and bills those with nothing in the way any more in a small run of its own, `rest_of`. After three tries for the same reason it waits until something about the payer, their memberships or the club has changed.

**Who decides.** `PUT /v1/clubs/{id}/billing/by-itself` takes a person with `settings.manage` and `billing.write` who signed in within the last ten minutes. Until somebody has decided, nothing starts, and the billing pages say so. It can also be decided when somebody confirms that the old system has stopped, and there **on** is the proposed choice. The decision is in Activity. Each run that starts this way has Harbor as `started_by` and names who decided it as `decided_by`. A key can pause (`POST` to the same path with `pause`), and can neither switch it on nor let it go on.

**Many clubs at once.** `POST /v1/billing/by-itself` decides for all the clubs it names, or for none. It takes the same rights at every one of them. `POST /v1/billing/by-itself/look` answers first what would change at each club, when Harbor bills it next, and which clubs are left out and why. The save takes `seen` from that answer and is refused when anything has changed since. A club that has decided otherwise, has no payment account that is on, or is refused by its provider is left out unless `also` names that reason. A club that another system bills, or that is closed, is always left out. The limit above last month stays as each club has it, and a club that is paused stays paused. Activity has a line for each club, and all lines of one save have the same `part_of`.

**Once for each month.** The database allows a club one started run by itself for a month, and one open run at a time. Two servers at the same second, a restart and a person who presses **Run now** at that moment all lead to one run. When Harbor was down over the hour, the run starts as soon as it is back. When a whole month went by, the run of the next one takes it in, because a run looks one month back. An hour that the clocks leave out is the next one there is, and an hour that comes twice counts once. While Harbor and its database do not agree on the clock of a club, nothing starts there, and the month is billed as soon as they do.

**When it stops.** Trouble with one payer never stops the others. Before it starts, the whole run waits, with the reason on its page, when the sum itself cannot be trusted. Nobody is charged then:

- For some payer the difference to last month is not the sum of its reasons.
- It is further above last month than the club's limit, 25 percent to begin with, and by more than ten usual bills. Yearly payments do not count towards it. In the first three months new memberships do not count either.
- Somebody pays by card or bank account, and no payment provider is switched on.
- The payment provider does not accept the club's key. The run starts within the hour after a person says that it works again.
- Another system charged these members, and nobody has confirmed that it stopped.
- The month could not be worked out. Harbor tries again every hour.

A run that stopped is looked at again every hour, and starts once the reason is gone. A person can start it as it is.

**An amount that is far too high** sets its payer aside, and the others are billed. It is a price of more than five times what the plan cost before, a price of more than five times what this member was last billed at, or a bill of more than ten times the usual one that has more than doubled. What the plan cost before is what the member in the middle was last billed at. With fewer than four it is the lower of what they were billed at and the list price. A price they were billed at before is not asked about, and neither is somebody who comes from a low price to the one the others pay.

A new price of a plan is one question for everybody who pays it: "Gold went from $49.00 to $490.00 at 38 members. Is that right?" It names the first day and who typed the price. When they paid different prices before, it names both, or the lowest and the highest. It also says how many others wait because they share a membership with one of them. An extra has no list price, so the same name paid as often counts as the same extra: its price is held against what others and this member were last billed for it. One that nobody was billed for yet is held against what the others with it pay and against the price of the member's plan: more than five months of it when the extra is paid monthly or once, more than twelve when it is paid yearly. For a member whose plan costs nothing it is always asked about. It is asked about in the same way, once for everybody who pays it.

Harbor asks about these amounts and no others. A price that is wrong by less, or a new extra under a new name that costs less than the limits, is billed. The same questions cover what else can reach a bill:

- **Days that were billed already.** When they cost more now, their new price is held against the same limits. All that is billed later for one membership is asked about when it comes to more than five months of its price, or more than a year of a yearly one.
- **Late cancels and no shows.** A fee of more than five times the usual one is asked about once for everybody who gets it, and the very first ones when they are more than a month of the plan in the middle. After a no, a person lets the fee go.
- **Leaving early and freezes.** They are held when they are typed. Leaving early costs at most what is left of the commitment, a month of a freeze at most a month of the membership, and a freeze that is paid once at most the months it is for. A person with `memberships.except` can go above it with a reason. An API key cannot. One that is above it all the same, such as one from before this limit, is asked about once for each amount, and so is any fee for a freeze on a plan that costs nothing. After a no it is undone, as long as it is on no bill, and entered again for the same days. For days that have passed this takes a person with `memberships.except` and a reason, goes back to the first of last month at most, and is refused when a bill of the membership was made after that day. A fee typed against the terms is an answer for that membership, so the run does not ask about it.
- **Joining.** The joining fee of a plan is asked about once for everybody who pays it when it is more than five months of their price, or more than a plan that is paid once. On a plan that costs nothing it is always asked about. After a no, a person lets the fee go under **Months not billed**, and the days are billed without it.
- **Tax.** The whole run stops when tax adds over 5 percent more to the bills than last month, or over 30 percent where there is no last month.

A part that a company or somebody else pays is always a part of a price, and the database refuses parts that come to more.

A price of one member is asked about at that member, with the amount and what it was last month. The billing page and the run name these members beside the other questions until each is answered. The questions come when the run is worked out three days before, on the billing page and in the run.

A person with `billing.write` who signed in within the last ten minutes answers, and the answer stands in **Activity**.

- **Yes:** the same run goes on and bills them. The answer holds for that price from then on, and a new price is asked about again.
- **No:** nobody is billed at that price. They stay listed until the price is corrected, one member at a time, and Harbor bills them the next day. The question leads to the list of them. A price or an extra that is on no bill yet can be undone on the page of the member, also after its first day and in a month that was billed before it was typed. When it is only changed from a later day on, the days before are asked about at the member.

A key cannot answer. A yes to a price is no yes to the total of the month, which has its own limit.

**Far below last month** does not stop a run, because whoever is in it is billed rightly. The run and the billing page say by how much and for which reasons.

**Who hears of it.** Harbor sends an alarm to the address given at the install, once for each run: `billing_stopped` when one stopped or paused, `billing_waits` when one waits for approval or left payers out after several tries, and `billing_below` when one came to far less. [Alarms](../alarms.md#trouble-that-harbor-found) says what to do. The run also stands under **Needs attention**, and an event goes to your other software. When all went well, nobody hears anything.

**What it leaves to a person.** Harbor never lets a paused run go on. A club that another system bills is never billed, also not in a rehearsal of its move. Where Harbor has taken over and nobody has let it charge yet, the run is worked out, waits and says so. The first run after a move is started by a person and begins with a small group. A month in which nobody has anything to pay, such as one the system before has billed in full, ends by itself without a question or an alarm, and the next run is still the first one. When another run stands paused at the hour, or the first run is still to be made, an alarm says so once a month.

**A month without a run.** Harbor keeps from which month to which it bills a club by itself, also after somebody switched it off. When the day of a month passes and no run begins, because billing is paused or Harbor was down, the billing page names that month from then on, and `billing_waits` says it once. A run takes in the month before its own. No run goes back further than that. The page names such a month and leads to **Months not billed**, where a person bills it or decides not to, once a later month is billed.

**After the database was put back.** Whatever a run starts, whoever started it, is also written down outside the database: the run before its first charge, and each payment before it is asked for. When that cannot be written, the run charges nobody more until it can. When the database does not know what stands there, it is from an earlier time. Then an open run pauses, no run starts by itself, and nobody more is charged until a person has compared the payments with the provider and lets it go on.

### By a person

**Run now**, under **More**, starts the month before its hour. While nothing stops a run that Harbor bills by itself, no button to start it stands on the page. A club that Harbor does not bill by itself does the same for every month:

1. **Look.** Harbor works out the month for every payer and saves the result without billing anyone. The page gives the total, why it is not what it was last month, and the payers somebody should look at first: no way to pay, an expired card, days that were never billed, an amount far above the others.
2. **Start.** Each payer is billed exactly what was shown. Whoever waits for an answer about an amount far above the usual is not billed in this run, also when a person starts or approves it, and is billed once somebody says yes. When everybody waits, the run does not start and says so. A membership that changed since is set aside with a note and is not billed, and the payer's other memberships are.
3. **Watch or pause.** A pause lets the charges on their way finish and begins no new ones. Going on picks up whoever is left.

A payer's invoice, its ledger lines and how far the membership is billed are saved together. The charge follows with a record of its own. So a run that is cut off anywhere leaves each payer either billed or not, and starting again finishes the work. The tests stop a run at every single step, start it again, and compare what the provider took with what Harbor recorded.

**When something goes wrong at one payer**, such as a lost connection or a row somebody else holds for longer than ten seconds, the others are billed all the same. The payer keeps the reason, and the page of the run says how many are not done yet. While somebody is left, the run is tried again after 1, 5, 15 and 60 minutes, and the page says when. A try that brought at least one payer further begins that count anew. When somebody else is at the run, or the database cannot be reached, that is no try, and Harbor looks again a minute later. The same holds while Harbor and its database do not agree on the clock of the club: the page says so, the run does not pause, and it goes on by itself once they do. The regular work looks every few minutes for a run nobody is at, also after a server has died, and goes on with it. One worker is at a run at a time. **Try now** does not wait. After five tries that came no further the run pauses, says why, and writes the event `billing_run.trouble`. When somebody lets it go on and the same payer fails once more, that payer is left out and listed under **To look at**, so that one payer does not hold up the month. In a run that started by itself this happens without anybody, as long as it is at most five payers or one in twenty. With more, it pauses. Their month is not lost: they stand under **Needs attention** and on the page of the run, with the reason, until they are billed or owe nothing for these days any more. **Work out what is left** on that page bills them for the same month, once, also when it is long ago, and the run of the month after picks them up too. A bill that was made by then is charged by itself later, once. A charge that may have been sent is only asked about, never sent again.

**When a club or a payer goes back during a run**, whoever is not billed yet is held back, and whoever is billed is not charged. The bills that were made stay on the page of the run and on the list of the move.

**Approval.** A club can ask that somebody approves each run, and one run can be held for approval on its own. Whoever worked it out cannot approve it, and the database refuses to start it without. A run that starts by itself waits for the approval and says so once. It bills what was approved. What changed since is set aside, and so is whoever waits for an answer: an approval is not an answer.

**Billed and charged.** Account credit, and what was paid ahead, pays a bill before a card is charged. The preview says for each payer what is billed, how much of it credit pays (`credit_used_minor`) and what is then charged to a card or a bank account (`charged_minor`). The run has the same sums. Whoever is sent an invoice or has no way to pay is billed and not charged, so `charged_minor` does not have them. `by_how` splits the whole bill into card, bank account, invoice, no way to pay and `credit`. The preview and the run count credit with one function. Credit that waits for somebody to look at it is not used. Whoever is charged while such credit waits has it named (`waits_minor`), and stands first among the people to look at. When a payer has two bills because they pay with two cards, the first bill in the run uses the credit first. Credit that is given or used up between the preview and the hour is counted again at the hour. New credit makes the charge smaller. Whoever would be charged more than was said, because their credit is gone, is set aside like any other change since the preview. When a card is refused, the credit stays on its bill, and the next card is charged what was said.

**What a run comes to.** The total of a run, how it is paid, what it is for and why it changed count only who is billed in it. Whoever is held back, or owes nothing any more, is counted apart (`not_billed_minor`, `not_billed_payers`), and is left out of last month as well, so that every list adds up to the total. Before the start these are the payers who wait for an answer. Whoever shares a membership with one of them waits as well, because they are billed together, and `waits_for` says whose answer it takes. Those who have nothing to pay this month are counted as `nothing_to_pay`. Billed, not billed and nothing to pay together are everybody in the run.

The limit, the reasons for the difference and the comparison with last month all go by what is billed. A month in which credit pays a lot does not look like a fall.

**A few first.** Start with a number of payers, or with chosen ones. They are billed and charged, and then the run pauses so that you can look at the result before anybody else is billed.

**The check at the end.** Harbor goes through every membership that runs in the month and puts each in one of three lists: billed, excused for a named reason (frozen, free, paid ahead, billed before by another system), or to look at (not billed, still charged by the other system, not paid, no answer from the provider, paid too much, or billed days that a person has to decide on). It counts the days from the memberships and not from what the run worked out. Members whose freeze has nothing that ends it are named as well, because nobody pays until somebody looks. So are the corrections the next run will make, credit that is left for somebody who has no more bills, changes to days that another system billed, and fees for late cancels and no shows that are on no bill or are to be given back. The run keeps how many are left to look at. `GET /v1/billing/runs/{id}/check`.

Days that nobody was billed for are listed with what they cost, before any tax that is added.

Payers who share a membership are billed in one step, so there is never one half of a shared bill. While another system still charges one of them, or took a payment beside Harbor that nobody has explained, nobody is billed for that membership. The check then names who is in the way and what to do (`in_the_way`), and not only the member's own payer. Once Harbor charges everyone who pays, the next run bills the days it missed.

### Months nobody was billed for

A run that leaves a payer out does not lose the month. `GET /v1/billing/unbilled` lists every month of a club that no bill has, with the member, the days and what they come to, also when later months were billed since. The overview names them for each club under **To decide**. A joining fee that is still open has a line of its own there (`joining_fee`), so it can be billed or let go apart from the days. A month leaves the list in one of three ways:

- **It is billed.** The next run bills it when it is at most one month back, also one that starts by itself. Whoever waits there for an answer about a high price is billed after the yes. The list says which price it is, from what to what, and so does the page where a person bills the month. Billing one member by hand is no answer for the others who pay that price. Later, a person does it with `POST /v1/billing/unbilled/{membership_id}/{month}/bill`. That makes an invoice for each payer, taxed as on that month, and charges nobody. The amount somebody saw is sent along, and another one is refused.
- **Somebody decides not to bill it**, with `POST /v1/billing/unbilled/{membership_id}/{month}/let-go` and a reason. Activity keeps the name and the reason. It cannot be taken back.
- **It costs nothing any more**, for example because a freeze was entered afterwards.

**Members who left** have no later bill that would find a missed month. So Harbor checks every hour for memberships that ended and still owe something for a month without a billing run, and adds them to the list. A last day in the past that is entered later is found the same way. At a club that Harbor bills by itself, these are the months no billing run took while that was turned on. At any other club, they are the months between its first billing run and its last. Harbor never bills these members by itself. The page has one line for each month, such as "September 2026: 12 members who left, $1,140.00". Open the line to see their names.

**Every day has a place.** After each billing run and once a night, Harbor goes through the days of every membership in months that no later run looks at. If a day costs something and is not billed, not decided and not on the list, Harbor adds it to the list. This includes the days before a member's first bill from Harbor. It bills no one for it. The log then says which club and month it was, and how many entries were added.

For a member who came from another system, this starts the day after the last billed day in the file, or on the day Harbor began to charge at the club, whichever is later. The first bill from Harbor keeps that last billed day. If neither is known, the page names the member under **Not known until when the other system billed**, and the list of clubs says how many there are at each. Until the day is known, no billing run bills any day of that membership, not even the run's own month, because the other system may have billed it too. On the page of a run such members stand last under **To look at**, with the reason **No last billed day**, and the club counts each of them once. The page shows what the month of the newest run would cost, and the run's own page says how many memberships it leaves out for this reason. Add the last billed day to the memberships file and load it again to settle it. Harbor then bills from the day after it. A membership that was sold in Harbor is billed from its first day. A member who was free in the file owes from the day Harbor set a price. An extra that was sold in Harbor counts from its own first day, also while the other system has billed the membership further ahead.

**Several at once.** Tick the members in one month, then bill them, or decide not to and give one reason for all. Each payer gets an invoice, with one of its own for a joining fee, each member gets a line in Activity, and no one is charged. If a high price still needs an answer, that member is left out. Open their line to decide. A program can do the same for a person who signed in, with [work on many rows](../developers/long-lists.md#do-one-thing-to-many-rows).

Both take a person, never a key. Letting go more than the club's limit needs `billing.refund`. The limit covers everything one person lets go at a club in a day, so many small amounts count like one large one. The table `billing.missed_days` keeps each day once. Only a day that was billed by hand, given back by a run and owed again when the club goes back is there twice: as billed, and as waiting for a person. The database refuses to mark the second one as billed, and the database refuses a bill of a run for days that were settled there. A bill by hand is corrected like one of a run when the membership changes later: the next run gives back what was paid for days after a last day that was moved earlier, and bills them again when it moves back. Days that were let go stay let go. Only the days that were on the bill, or that somebody let go, are settled. Whatever opens afterwards in a month whose run is over, such as days after a last day that moved later, is listed at once, also when the next run would still bill it. The first days of a new membership or extra are not listed while the member stays, because the next run bills them. Once it is known that the member leaves, or when the club goes back to its old system, they are. Going back also lists days that a run gave back and that are owed again, because no run comes to bill them. That includes the extras Harbor added, which the membership loses then. They are billed in the old system, and in Harbor a person chooses not to bill them. Days that another system billed are never listed, and neither is a gap that may be one of its bills. Whoever another system charges now stays on the list and cannot be billed.

### Days billed by the old system

When a club moves in the middle of a month, the periods its old system billed are recorded with that system's name and its bill number. They take part in the same rule as Harbor's own, so Harbor starts on the first day after them, and recording a day that Harbor has billed is refused. A credit note does not free the days again. Change the membership, and the next run bills the difference.

### Days that another system's files call paid

A file can say that a membership is paid up to a later day than Harbor has billed, also after Harbor began to charge. Harbor keeps its own row, whatever the import was told about replacing rows, and bills none of those days until a signed in person has said who is right. The payer waits in the run like somebody whose amount is far above the usual one, together with everybody who shares the membership, and `said_paid_to` gives the day. The question is asked again before each charge, so a file that comes between the bill and the card still stops the card. The database refuses such days as well, for a run and for a single month.

`GET /v1/billing/said-paid` lists the questions, and `POST /v1/clubs/{id}/billing/said-paid` answers them, with a reason and never with a key. When the row also changes the price or something else, `differs` shows it until somebody has said yes to it on the import. Neither answer counts for the other: the import keeps the last billed day of Harbor when the change is let in, and while the change is still open Harbor is right about the days only with `at_prices_minor`, the prices that the person saw. The change then waits until these days are billed, also when somebody has said yes to it before. Days that the files are right about are kept as billed by the other system. Otherwise Harbor bills them, and whoever waited in a run is billed there. That run also bills them when a later file takes the question back. A bill of Harbor's for the same days is listed too: `billed_too` is `open` while it can still be charged, and `closed` when it is paid. Then it may be paid twice, nobody waits for it, and nothing is given back by itself.

One question is kept for each membership, system and day. The same file asks nothing again, and an answer stays until the files give another day. A last billed day before Harbor's own asks nothing, unless Harbor has not billed since: then the row is refused, because days could be billed twice. A month that was passed over is not billed, also when later ones are, so a file that calls it paid is asked about, and nobody can bill it by hand before that.

Harbor keeps the last billed day that the last file gave for each membership, also where it asks nothing. When the look at every day finds a month that nobody billed and that file called it paid, the question is opened then, and the month is not on the list of months not billed until somebody answers.

### Months billed in part by the old system

When the old system billed the first days of a month and somebody pays a fixed amount of it, Harbor cannot know how much of that amount was on the bill there. Nobody is billed for the rest of that membership until a person has said it. Everybody else is billed, also the same payer for other memberships. A year that is paid at once works the same way, with one amount for the year. A share in percent asks nothing, and neither does a membership or a part that began after the last day the old system billed.

A run leaves the membership out when it is worked out, so the amounts anybody looks at are the ones that are billed. Each payer of it has the membership in `billed_in_part`. Whoever pays nothing else waits for an answer.

`GET /v1/billing/unbilled` names these months in `in_part` from the day Harbor charges, before any run has met them. `in_files_minor` is what the files say. It is there only when they have exactly one bill of this payer for this membership up to that day, or one payment and no bill, with nothing given back or disputed. `POST /v1/billing/unbilled/{membership_id}/{month}/rest` takes the answer for everybody who pays a fixed amount and bills the rest in the same step. With `/rest/preview` it says who would pay what and saves nothing. Both take a person and never a key, and they refuse an answer when a part or the price has changed since it was shown.

The table `billing.billed_in_part` keeps each answer, and Activity has the payer's account, the amount, the month and the reason. A later correction of the same days counts the answer as well. The database refuses a bill for the rest while nobody has answered. Deciding not to bill the rest needs no answer.

### Who charges a club

Who charges is kept in one place, by payer and club, and the guided move is the only way to change it. Memberships or stored cards that come from another system put that system on record, unless somebody has said already who charges the club, or Harbor has billed there or has a paid membership there. Until somebody confirms that it has stopped, for the whole club or for some of its people, the database refuses to save a charge or a billed day of Harbor's. The confirmation looks at how every one of these payers will be charged, in the same transaction, and refuses while something open is not accepted by name. The first run after it has to be approved by somebody else and begins with a small group. Until then every billing page says in one line that the other system charges the members of this club. How a club gets there is in [Moving payments](../moving/payments.md).

### Comparing with the old system

A run made to compare works out a month as if Harbor had billed all along, and can never be started. Give it the other system's file with a payer and an amount on each row, and it lists every payer who is only here, only there or different, the largest difference first, with what Harbor counted. `POST /v1/billing/runs/{id}/comparisons`.

## Payments

| State | What it means |
| --- | --- |
| `sent` | Saved, and the provider is being asked |
| `unknown` | The provider was asked and no answer came. Harbor asks what became of it, and does not charge again |
| `pending` | On its way, as a bank payment is for some days |
| `paid` | Taken, and in the ledger |
| `declined` | The bank said no |
| `missed` | The provider never had it, or somebody looked there and did not find it. Nothing was taken |

Whoever presses a button has an answer within ten seconds. When the provider takes longer, it is `sent`, and Harbor goes on asking without them, about the same payment under the same key. Meanwhile the payer is held, so pressing again takes nothing, and the page shows the end when it comes. The same goes for refunds, pages to pay on, card readers and storing a card.

When a Harbor server is told to stop, it asks nothing new and waits up to 50 seconds for the answers that are still open. If it is cut off before that, the hourly work asks what became of them. It starts by itself, on AWS and on a server.

A provider remembers a charge's key only for some days. A charge or refund older than 20 hours is therefore only ever looked up, and never sent again.

Before that, asking what became of one can send the same once more, and take the money now if the first never arrived. So before every question that can move money Harbor asks whether it still may: not when the card or account was removed, the bank questioned an earlier payment since the charge was asked for, less is owed, Harbor may not charge the payer any more, or, for a refund, the payment was taken back. Then it only looks. Stripe has a list to look in. What is there counts. What is not there stays open and the payer stays held for at least a day, because the first question may still arrive. Adyen has no such list, so a person looks.

Every repeat of a charge or refund goes to the address and the merchant account the first one went to, also when the settings have changed since. A provider's regions do not know each other's keys, so the same charge at another address could take the money twice.

If a provider takes another amount than it was asked for, Harbor records what was really taken and marks the payment for somebody to look at. What it took above that is held apart like money that came twice.

**Who may be charged** is asked of the database, `platform.may_charge(club, person)`, when a charge is saved and again right before it is sent, also when Harbor asks what became of it. Every charge goes through `payments::send`, which asks. One that may no longer be sent is recorded as `missed`, nothing is taken, and no debt is opened for it. A billing run holds such payers back and lists them.

**Notices** from the provider can get lost. Every hour Harbor reads Stripe's list of events from the last look on, with a day read twice, and once a day the lists of disputes and early fraud warnings. What is found goes the same way as a notice and has the same id, so whichever comes first counts, for all clubs with the same keys. `billing.provider_look` holds how far the list was read, and moves on only when everything was read and written down. The first look leaves out what is about payments Harbor did not take. At Adyen, the daily dispute report does the same for disputes. What was left out is read again when a payment turns out to be Harbor's. A payout with a line for a dispute that nobody told of counts as that dispute too, unless it is in another currency than the payment.

**Notices** from the provider arrive at `/v1/payments/notices/{account}`. The signature is checked before anything is read. The same notice twice counts once, and they may come in any order: a dispute that arrives before its payment waits for it. It is acted on as soon as the payment is paid, and the daily work goes through everything that still waits. When a bank debit was allowed and could not be collected, a late notice that it was allowed changes nothing. A notice about a payment Harbor did not make changes nothing. A notice that names a payment of Harbor and says more than Harbor knows, but cannot be acted on, holds the card: it is not charged by itself any more, the payment is listed as `news` at `GET /v1/billing/failures` at its own club, and `billing_work` rings until somebody has allowed the card again or the notice could be read. The hourly work reads every such notice again. This happens for example when the notice arrives at a club with other keys. When it fits no payer, or several, it is listed at `GET /v1/billing/notices`. Clubs that share a merchant account and its keys at Adyen can have all notices sent to the address of one of them. Each account with the pretend provider has a random key of its own for its notices. It is made with the account, and no screen, answer or export shows it.

### The same money, once

- **A question is not a no.** When Harbor asks about an old charge or refund and is refused, for example because a key is missing, it still does not know. Nothing is charged again.
- **Cash beside a card.** While a card or bank payment has no final answer, cash, checks, wires and gift cards are refused (`no_final_answer`), unless a person who signed in says `even_if_open`. A key cannot, since a program never knows how a payment ended. Before a charge leaves, and before each time it is repeated, Harbor reads again whether what it is for is still owed.
- **Not while the provider is being asked.** During those seconds nothing that makes less owed is written down: no cash, check, wire or gift card, no deposit that is matched, no credit note and no write off, whatever staff say. The answer is `409` with the type `being_asked`, nothing is changed, and the charge goes on. A round of questions sends nothing later than four minutes after it began and is mostly over in ten seconds. When the program stopped halfway, five minutes after its last question count as the end. The regular work leaves such a payer for the next hour. News from a provider and an import are never refused, since the money has moved by then.
- **Never sent, or perhaps taken.** A charge that is stopped before anybody asked for it ends as not sent. One that was asked for even once stays open and is only looked for, also when cash was taken for the same.
- **Beside a page or a bank debit.** Before other money is taken, Harbor has the provider close the page the payer has open and waits up to ten seconds for its word. Paid meanwhile, the money is refused. It is refused as well for half an hour after the page was closed, because somebody who had begun to pay there may still confirm it with their bank, and as long as there is no answer (`page_open`), and so is money for what a bank debit pays that the bank has already (`with_bank`). A person who may take payments and has just signed in can go on with `open_reason`. A key cannot. It stands in Activity as `payment.taken_beside`, and the other payment stays listed until it has ended.
- **More than is owed** is only taken with `more_than_owed`. The rest becomes account credit.
- **A place that ended.** From the moment a billed place in a program ends until a person keeps the bill or takes an amount off, no run, step or installment charges anything for that bill, no credit is used on it and no reminder goes out for it. The database refuses the charge as well. A payment that a person takes goes through. A charge that already left is not called back.
- **Credit first.** Account credit is used before a card is charged, by runs, steps, installments and staff alike.
- **A refund takes back credit that came from the same money** before it lowers what was paid: credit the payment left, credit from credit notes on its invoices, credit from corrected days, and a refund that was returned. If the payer has spent that credit, they owe it again, and the payment says so.
- **What is handed over is booked as that.** A sale or a gift card paid with cash, a check or a wire is recorded with the whole sum, whatever account credit the payer has. Credit pays a sale only when somebody chooses it.
- **Gift cards.** A gift card pays what is owed at that moment, and the rest stays on it. Only with `more_than_owed` is the whole card used, or more than is owed, and the rest becomes account credit. While nothing is owed it is refused without that. A refund for a gift card covers at most what is left on it, and the card gets smaller by that much. At the front desk the amount is taken off while the card is held, in the same change as the sale, and only a person who signed in can do that. A return gives the card back at most what it paid for that sale, and nothing that was paid another way. A card pays only at its own club and in its own currency. The database holds to all of it.
- **Taken back once.** What banks and the provider take back from one payment, less what came back, never comes to more than was taken. The database holds to it. A second notice for the same money is kept under its own name and counts nothing, and a person sees it when the amounts do not fit. When the first one turns out to be won, the second one counts.
- **Collected after all.** A provider can go on trying to collect a card payment for ten days. Until then nobody can write it off as not collected, unless they confirm that the provider says so. When the ten days are over without another word, the payment moves to the top of what needs a decision, and it cannot be marked as looked at any more. It says to ask the provider, with the reference to ask for. `collected` counts it as paid. `not_collected` makes it owed again, and it is charged only after somebody allows that. Harbor charges nothing by itself in either case, and a notice that comes after the decision counts once. If the money comes later all the same, it counts, a new charge that has not left is stopped, and a person sees it when something else was paid meanwhile.
- **Paid out and taken back.** A provider can pay a club before it has the money, and take that back when the money does not come. The payment then says since when the money is missing, that it can still arrive, and that charging again can take it twice. There is no end to this time, so only a person ends the wait, with a reason and a fresh sign in. If the money comes later, the payout says so. It counts once on this payment. When something else was paid meanwhile, the rest is account credit, and the payment names the other one, for a person to give one back.
- **A payment cancelled at the provider** counts as not taken. It is owed again, and a person decides whether it is charged again.
- **Nobody charges** is never quiet. When a club's memberships came from another system and no move is planned, or a switch was never confirmed, Today and Billing say so, with the number of memberships and what they come to in a month. The daily work sends `billing.nobody_charges` for as long as it lasts.
- **None means none.** A payer whose preview showed no way to pay is not charged with something that was found later.
- The database lets one charge for a payer through at a time, also when two come at once.

### On AWS

The functions that reach the database have no way out to the internet. A question for a provider is a small file under `payments/asks/`. A function outside the network, which is the only one that may read the provider's keys, asks it and leaves the answer as a file that starts the worker. It cannot reach the database.

The bucket can announce one file twice, also at the same moment, and a question comes back when the function stops halfway. So before it asks for money the function writes a mark under `payments/begun/` that only one can write. When the mark cannot be written, nothing is sent. Whoever finds it asks only what became of the money, and a card reader is never asked for a second payment.

- **A refusal counts as "nothing was taken" only when it is certain.** The one that was refused closes the question, and after that no late delivery asks it. When somebody asked again meanwhile, or the regular work asked about the same payment, the payment stays open. The same holds for a refund, so staff cannot give it back a second time.
- **What a person stopped is never sent again.** Letting go of a payment, recording cash for the same bill, a credit note or anything else that leaves less owed first writes a mark under `payments/stopped/`. Whoever asks writes a mark under `payments/asking/` right before every request that can move money, repeats included, and then reads whether it was stopped. Whoever stops writes first and reads second too, so one of the two always sees the other. A stopped payment that was asked for before is only looked for, wherever its question waited and for how long. The mark of whoever asks stays until the answer is recorded, however long that takes, because a payment that was taken looks open until then. When a mark cannot be written or read, nothing is sent, and nothing is let go. While the provider is being asked, a payment cannot be let go of. That ends five minutes after a question that got no clear answer, by the clock of the store. When the function stopped halfway, it ends once the question has come back, and after two hours at the latest. When a round of questions ends without a clear answer, its mark says so, and from then on other money can be taken. An answer that is there and was not recorded yet is recorded before anybody can let go or take other money. When that fails, the payment says so, and the regular work tries again every hour.
- **News from the provider stops as well.** When a notice, an answer or a report says that a payment was taken back or is disputed, that the bank questions a card, that a card is gone, or that the same bill was paid after all, Harbor stops the refunds and charges this makes wrong before it saves the news. One that is being asked for at that moment stays open, is only looked for and is listed at once. When the mark cannot be written the news is not saved and is read again. A move that begins, and a first import of cards or memberships, stop what Harbor had asked for before in the same way. The hourly work looks for whatever is left.
- **What comes in although less was owed pays only its own bill.** The rest stays as credit, the payment is listed, and that credit pays no other bill until somebody has decided about it. That holds for a card charged once more, a page that was paid late or twice, and whatever a provider took above what it was asked for. A refund the bank returned is credit like any other: it pays what they owe before a card is charged, and only what is left of it waits to be sent back.
- **Money that came twice stays listed.** While any of it is still on the account, the payment says how much, as `twice_minor`, and cannot be marked as looked at (`paid_twice`). It stands before everything else there. The sum is never more than the least credit the payer had since the money came, so credit that was given later is not taken for it. It goes off the list once all of it was given back, or once a person who signed in keeps it as credit with a reason, `POST /v1/payments/{id}/keep-credit`. A key cannot. That stands in Activity as `payment.kept_as_credit`. The credit pays what is owed at once, the oldest bill first, with a line `credit.used` for each bill, and the rest pays what comes next. While a card is being charged for one of these bills, it is refused, so that nothing is paid twice. A dispute or another note about the same payment does not take it off, unless the bank takes the money back for good. When the bank takes back only a part, the rest pays what is owed at once. While a charge or a refund of the payer is on its way, that is left to the regular work. A refund that the bank returns, and what a provider took above what it was asked for, are listed in the same way.
- **A question is only repeated where it was first asked.** Its settings are kept with it. When staff change the merchant account, Harbor goes on asking at the old one about what was charged there, and a refund or a cancellation goes there too. A new key counts as long as it opens that account. One that does not leaves the payment open. Notices of the old merchant account are still taken in.
- **An old mark can be gone.** The bucket keeps marks for 15 days. A question is then far older than the 20 hours in which it may ask for money, so without its mark it can only ask what became of it.
- **A notice is kept until it was read.** The provider is told that Harbor has it as soon as it is stored, so it is not sent a second time. How old its signature is counts from the moment it came, however late it is read. One whose signature does not fit is kept under `notices/unread/` for 30 days, because the key can be the wrong one. It is read again when the keys of its account have changed, and not before, since anybody can send one that is made up. Up to 20,000 are kept for one account, the first ones first, and the log says when there is no more room. They are looked at only after the answer to a question is stored, and for 20 seconds at most.
- **Each answer has a file of its own.** What is certain stays, in whichever order answers are recorded.
- **At Stripe, "it is not there" counts only at the account that was asked.** Accounts of one organization can share payers and cards. Harbor keeps Stripe's own id of the account, or a print of the key, before it asks for money. With a key that may belong to another account nothing is asked again, and the payment stays open for a person. A restricted key needs permission to read its account for this. Without it, a new key cannot answer for the old one.

### In the demo

A copy of [the public demo](../demo.md#billing-in-a-demo) has only the pretend provider. Its questions are answered inside the program and none is written to `payments/asks/`. On AWS a demo is made without the function that calls providers and without the secret for their keys.

### Set up a provider

1. Put the keys in the secret whose name begins with `harbor-<name>-payments`, in AWS Secrets Manager. The names on the left are yours to choose:

   ```json
   { "harbour": { "api_key": "...", "notice_secret": "..." } }
   ```

   On your own machine, put the same in a file and name it in `HARBOR_PAYMENT_KEYS`.
2. In **Billing**, **Settings**, add the provider and type the name you chose. Harbor never asks for the key itself.
3. Tell the provider to send its notices to `https://<your address>/v1/payments/notices/<account id>`. The settings page shows the whole address.

Cards and bank debits can go through one account or two. A payer whose memberships are paid with different ones gets a bill and a charge for each.

When the usual way to pay is removed and others are stored, the person removing it says which one is used from then on, or none. Harbor never picks one by itself. Somebody with none chosen is listed under "no way to pay" from that moment, not only when a run is worked out.

### Writing an adapter

An adapter is one file in `crates/harbor-server/src/billing/provider` that answers the questions in the `Provider` trait: charge, what became of a charge, refund, what became of a refund, a page to store a way to pay, payouts, and reading a notice. An answer that is not a clear yes or no is `Unknown`. The pretend provider next to it can fail in every way, and shows what each answer leads to.

## Failed payments

What staff do about it is on [a page of its own](../payments/when-a-payment-fails.md).

Every provider's code leads to one cause, and the cause to what happens. The list of codes is in `crates/harbor-core/src/paying/after.rs`. The words that come with a code decide nothing. A code that is not known is never charged again by itself, and a person looks at it.

| Cause | For example | Charged again by itself | Staff can charge it | What has to happen |
| --- | --- | --- | --- | --- |
| Not enough money, the bank said no, the bank could not be reached | 51, 05, 91, R01, R09 | Yes, on the days of the steps | Yes | Nothing |
| A problem at the provider | Adyen 4 | Yes, and it does not count against the payer | Yes | Nothing |
| The bank wants the payer to be there | 1A, Adyen 38 | Not for this debt. The next bill is charged | Yes | Send a link to pay |
| Tried too often | Adyen 46 | Not for 30 days | No | Ask for another way to pay |
| Suspected fraud, an unknown code, R06, R17, R31 | 59 | No | Yes | A person looks and allows it |
| A dispute, a question from the bank, a fraud report | | No, from the moment it is known. Winning allows it again, losing does not | Yes, once it is known | A person decides |
| Closed, lost, stolen, frozen, expired, wrong number | 41, 43, 46, R02, R03 | Never | No | Ask for another way to pay |
| The payer took the permission back, or never gave it | R0, R1, R3, R05, R07, R08, R10, R11, R29, R51 | Never | No | The payer agrees again, and a person writes down how |

- **Bank debits.** One that came back for lack of money is sent again at most twice, within 30 days of the first. Both count for the first debit, also when the debt looked settled in between.
- **Cards.** One that was refused 6 times in 30 days is not charged again before some of these are older. The tries of runs, steps, installments and staff count together. Card networks fine more than 15.
- **One account, several payers.** A bank account that is finished is finished for all of them, where the provider says enough to recognize it. Agreeing again counts for one payer.
- **One card, several clubs.** A payer can have the same stored card at several clubs that collect through the same account at the provider. The limits count the card over all of them. After it was declined at one club, no other charges it by itself on that day. What waits for a person, what ended the card and what replaced it count at all of them, and one decision frees them all. A payment without an answer holds only its own payer, and so does one that the provider refused before any bank was asked. The other clubs read that a payment at another club is the reason, and not at which.
- **Before and after.** What stops a charge is when it was asked for, and not what asked for it. When something begins to wait for a person, every charge of that card that was asked for before is stopped, also one that staff asked for, since they could not know. One that staff ask for afterwards goes through. The same news told again changes nothing, and other news about the same payment counts as new. Harbor itself and an API key never count as knowing. A payer at a card reader or on a page to pay is there and pays. `billing.overtaken` decides it.
- The database checks all of this when a charge is saved, in `billing.why_not`. It is checked once more right before the charge is sent.
- **New details.** When a bank says that an account has a new number, that is no failure. The payment counts, and Harbor asks for the account to be added again. When a card network replaces a card, the stored card takes over the new date and digits, and stays the same card with its history.
- **On its way for long.** A payment that is still `pending` after 10 days is listed once for a person. It is not a debt, and nothing else is charged meanwhile.
- **A refusal of the club is no answer about a payer.** When the provider turns down the club's key or its account, the first such answer stops the charging of that club, and of every club with the same key. The payers stay as they were: no debt, no step, no message, no try used up and no day of grace lost. The run pauses with the reason, and a new one does not begin. Harbor charges again once a person says that the provider accepts the club: by letting the run go on, or for all clubs with the same key where they may bill (`POST /v1/clubs/{id}/billing/works-again`). That names the paused runs that go on in the same step, out of those that waited only for this. Each is written down by itself, and a run that was paused for another reason stays paused. It is only believed when nothing can have left before. A refusal that follows a question without an answer leaves that payment open. Which answers are about the club and which about the payer is one list for each provider, in the function `whom` of its file. What is not in the list counts as odd, and one kind of payment or brand of card that is not switched on is treated like it, since the others may well go through. Several in a row pause the run and are undone in the same way, once for each payer.
- **An odd refusal of one payer waits for a person.** No bank was asked, so it is no decline and does not count towards the limits of a card. The bill stays open and owed, and no debt begins: no message, no block, no fee. Somebody decides with `POST /v1/billing/failures/{id}`: `again` charges it once, and `ask_for_card` makes it a debt from that day. Until then `payment.still_needs_a_person` is sent every seven days for other software, and whoever has waited that long is counted in the overview (`waits_long`). Nobody gets an email about it.
- **A run that meets trouble pauses.** When the last five charges got no answer or met a problem of the provider, or ten of the last twenty were turned down with the same code that is not about money, the run stops before the next payer and says why. Somebody looks and lets it go on.
- **A refund and a return that cross.** When a payment is taken back while its refund is on its way, the refund stays open until the provider says how it ended, and the payment says that it may still go out. Harbor sends no refund of a payment that was taken back, neither again nor a new one. A question that already waits for the function outside the network cannot be called back and can still go out. When it does, the payment says that the payer may have the money twice, and they owe it.
- **How often debits come back** is counted for each club over 60 days, at `GET /v1/billing/return-rates`. The network for bank payments in the United States allows 0.5 percent because the payer did not agree, 3 percent because of a wrong or closed account, and 15 percent in all. Harbor warns from four fifths of a limit, and sends `billing.returns_high` once a day while it lasts.
- **What the payer agreed to** is kept with the words they saw, their version, the time, the address and the browser, and cannot be changed. `GET /v1/billing/accounts/{id}/agreements`. A bank account is not stored without it.
- **A card payment that could not be collected** is held for a person, because the provider can still collect it by itself for ten days. After that somebody asks the provider and says which it was.

## Unpaid bills

A payment that is turned down opens a debt at once. Any other bill opens one after the club's days of grace. What is owed without a bill, such as a sale on account or a balance that was brought along, counts from the day it was put on the account, and money received pays the oldest of it first. The steps that follow are rows the club can change: after how many days to try again, to say that a message is due, to ask at the door, or to hand it to a person. A new club starts with these:

| Days | Step |
| --- | --- |
| 0 | Message `payment_failed` |
| 3, 7 | Try again |
| 8 | Message `still_owed` |
| 14 | Ask at check-in |
| 21 | Hand it to a person |

- Each step is taken once. That stays so when the steps are changed: a step that is moved, or taken out and put back, is still the same step, and whoever had it does not get it again.
- A new step, or a new day for one, counts for debts that reach that day after the change, and for all that begin later. It never comes late.
- Changing the steps asks for a sign in from the last ten minutes. A key cannot do it.
- Whether a step may really charge again depends on why the payment did not work:

| Why it did not work | Days 3 and 7 | Days 0 and 8 say | Handed to a person |
| --- | --- | --- | --- |
| No money, the bank said no or was away, a problem at the provider | Charged again, what is owed by then | The bank did not accept it, and when it is tried again | On day 21 |
| The bank wants the payer there | Nothing is charged | [Pay with a link](#a-link-to-pay) | On day 21 |
| Closed, expired, wrong number, tried too often | Nothing is charged | Add another way to pay | On day 21 |
| No permission, a dispute, a question from the bank, an unknown code | Nothing is charged | What the bank looks into. Never that a payment was declined | At once |

- A payment that did not work has a message of its own, sent when the bank says so. On the later days for a message Harbor writes the event `debt.message_due` with the cause, and the message Still owed starts from it. A debt that no payment opened gets Still owed on the first day too. Both go out once the club sends messages, and say what the payer can do in the words that staff see as `to_say`. The bank's own words are shown to staff and never sent.
- Where trying again could not take any money, the page asks for a card and says why.
- A promise to pay holds the steps back until its day has passed.
- From the step `block` on, the door answers `owes` and the desk says "Not checked in yet" with the sum. Staff let the person in with a reason, which is logged as `door.opened_by_hand`. A door without staff stays closed and sends the person to the desk. A club without that step does not ask, also for debts that reached it before.
- Paying ends the debt and what the door asks at once.
- A debt is written off only when somebody other than the person who asked approves it.
- What was written off was never paid, so a credit note on that bill never gives it back. The write off gets smaller first, and only what was really paid for the bill becomes account credit. Money that a card holder disputes, or that a refund on its way takes back, does not become credit until that has ended. The invoice says how much can come off now, and why the rest has to wait.
- A bill with nothing left to pay is `written_off`, and not `paid`, as long as a part of it is written off. The list of invoices says what was paid on it. When a credit note has taken away all that was written off, the bill is `paid` or `credited` again.
- **Who owes is one number.** Overview, the clubs, Billing runs and Unpaid count the same payers: everybody with an account that has something unpaid, at the club it is owed to, companies included. Members shows the people among them. What is not due yet counts too, and account credit does not, because it pays what is owed as soon as it is given. Somebody who owes at two clubs is one payer. The database keeps one row for each of them, written together with what changed it, so that the list is as fast with sixty thousand as with ten. It is only for lists and counts. What is charged, held back or written to somebody is asked of the ledger itself. Once a day every row is compared with the ledger, and one that differs is put right and written to the log as an error.
- Owed also lists whoever is not being collected from yet, and says why: the day it is due, a payment on its way, a billing run that is not finished, the day the steps begin, or that Harbor may not charge them. The other views, such as Refused, hold only what is being collected.
- An unpaid bill is not added to the next billing run. The steps collect it.

## Refunds

One action, for all or a part of a payment, with a reason. The person also owes that much less, unless it is said that they still owe it. Staff without `billing.refund` can give back up to the club's limit on each payment.

## Matching with the bank

Each night Harbor asks the provider for its payouts and matches every line with a payment, a refund or a dispute. Whatever it cannot place is listed with the reason and held apart in the ledger until somebody says what it was. A line can come before the notice about its payment, refund or dispute. Harbor looks at it again when it hears of that, and each night, and places it by itself. What a person has settled stays. Cash, checks and wires are matched by hand: a deposit is made of payments, or waits until it is known whose money it is.

A payout is known by the number the provider gave it, so a report that comes twice books nothing twice. Each payout is booked whole or not at all, and each by itself: when reading a report stops, the next try goes on with the payout after the last one that is in. Until the last is in, the page says that the report is still being read.

Several clubs can use one account at the provider: the same key, and at Adyen the same merchant account. The bank then gets one sum for all of them. Harbor splits it. Each club gets a payout of its own with the lines of its own payments, refunds and disputes, and only that part is in its books. A line that fits no club, such as a monthly fee, goes into nobody's books and waits. The parts and what waits always come to the sum at the bank.

With all clubs chosen, **Payouts** lists these payouts with the part of each club and the lines that wait. Only somebody who may bill at every one of these clubs sees the list. Everybody else sees the part of their own club, and nothing about the others. A line that names a payment goes to its club by itself once Harbor hears of that payment. For any other line a person says which club it belongs to, and how they know. For a fee that names no payment they can tick **Do the same with such fees from now on**, after a sign in within the last ten minutes. The same goes for choosing another club later. The choice covers that kind of fee at that account only, and never a payment, a refund or a dispute. It is listed on the same page, where it can be changed or ended, and it is in Activity.

A payout that was split stays as it is when a club gets a key of its own later.

A card or bank payment that no payout has named is listed once it has waited longer than usual at this club. Usual is what nineteen of twenty payments took, in the ninety days up to the provider's last payout, and never less than a day. Before a payout report has named a payment, Harbor cannot know, and the page says so. Payments from before the first report are left out. The list only shows: nobody owes anything because of it.

## Permissions

| Permission | Allows |
| --- | --- |
| `accounts.read` | Seeing the balance, bills, payments and agreements of one member. A list counts as one member only when it is asked for one account, which the server holds to |
| `billing.read` | Seeing the lists of invoices, payments and debts, the runs, payouts, settings and the journal, and what companies owe. It includes `accounts.read` |
| `billing.write` | Billing, charging, taking payments, small refunds, and pausing the runs that start by themselves. What is about the whole club, such as working out a run and matching, also takes `billing.read` from a person. A key only bills accounts that Harbor does not charge by itself, records cash, checks and wires, and matches |
| `billing.refund` | Refunds and credit above the club's limit, and approving a write off or a run. No key has it. Taking on a risk before a switch, settling it, deciding about a failed payment and letting go of a payment page |
| `settings.manage` | Changing accounts, tax, debt steps and providers, and with `billing.write` whether and when Harbor bills by itself. Only by a person |

Approving, starting or resuming a run, switching on the runs that start by themselves or letting them go on, a write off, the provider, who pays which part of a membership, and anything above the limit take a person with a sign in from the last ten minutes. So does everything that could make somebody pay twice: taking on a risk before a switch and settling it, saying what a payment of the old system was for, letting go of a payment page, deciding about a failed payment, and bringing in or changing the tokens of stored cards. A key is refused there with `403`. What Harbor does by itself, such as the parts and debts that are due today, is no key and asks nobody. For the monthly run it goes by the decision of the person who switched it on.

Each counts at the clubs a person has it for. A record of another club answers as if it did not exist.

## Events

`billing_run.approved`, `billing_run.started`, `billing_run.first_done`, `billing_run.finished`, `invoice.issued`, `credit_note.issued`, `credit.explained`, `payment.coming`, `payment.differs`, `payment.paid`, `payment.declined`, `payment.refunded`, `refund.failed`, `dispute.open`, `dispute.won`, `dispute.lost`, `debt.opened`, `debt.message_due`, `debt.needs_a_person`, `debt.settled`, `account.blocked`, `account.unblocked`, `payout.arrived`, `billing.nobody_charges`, `billing.returns_high`, `billing_run.trouble`, `billing_run.stopped`, `billing_run.waits`, `billing_run.far_below`, `billing_by_itself.on`, `billing_by_itself.off`, `billing_by_itself.paused`, `billing_by_itself.resumed`, `membership.month_billed`, `membership.month_not_billed`, `provider_account.refused`, `provider_account.works_again`, `payment.pending_long`, `payment.needs_a_person`, `payment.still_needs_a_person`, `old_payment.needs_a_person`, `notice.needs_a_person`, `payment_method.renewed`, `payment_method.new_details` and others by the same pattern. They carry ids, and the cause where there is one, and no names or amounts.

Several payers can use one bank account. When a permission is taken back or an account turns out to be closed, Harbor stops it for all of them. It knows that accounts are the same from what the provider said when they were stored, or when they were last looked up with **Look them all up** on the page that moves payments. For an account that was stored before Harbor kept this and never looked up since, only the payer whose debit came back is stopped. A look at the provider counts from the next debit that comes back.

`payment.pending_long` is sent once for each payment, when Harbor first finds that nobody knows what became of it: a debit or a charge without an answer for days, a card reader that no longer knows the payment, or a page to pay on whose end the provider has not said for a day. It is not sent again when what is said about the payment changes. The payment stands under **Needs attention** until it is settled or a person lets go of it.

## A link to pay

Staff make a link for one payer (`POST /v1/billing/accounts/{id}/pay-link`). Whoever opens it pays what is due on that day, less their credit, on the provider's own page. The link works for 30 days, is shown once, and names the club and nobody.

- Opening it makes the payment and the page. The page can be paid on for an hour, and then Harbor closes it. Until it is known how the page ended, no run, no step of a debt, no second tab and no member of staff can charge the payer.
- No answer is never read as "not paid". Harbor asks the provider for the page by its id every few minutes. It does not need the payer's browser for that, and does not believe it.
- To give a page up, Harbor asks the provider to close it and then asks how it stands. The provider has to say that it is closed, and to say so again at least 30 minutes later. The wait is there for a payment that was begun just before the closing and is still being confirmed with the bank, which takes minutes. The length is Harbor's own choice.
- A page that asks for more than is still owed is closed, whatever made it less: a deposit that was matched, a credit note, a write off, account credit, a plan to pay in parts, two records of one person made one. That is written down at once and never waits for the provider. The regular work compares every open page with the books, a minute later on a server and within five minutes on AWS, has the provider close it, and tries again until there is an answer. The link leads to that page no more from the moment the change is saved, and says that this has been settled. A page that asks for no more than is owed stays open. A payment begun before the closing may still arrive. It counts once and is listed.
- A provider that says the page was paid counts, also before its notice. The payment is on its way and holds everything else back until the notice brings the provider's reference. Whatever the provider says of the page afterwards does not undo that.
- What is still open after a day, because the notice is missing or the provider does not answer, is listed for a person every day. Whoever may give refunds can then let go of it (`POST /v1/payments/{id}/let-go`), after saying that they looked in the provider's own records and what they found. That is audited. It is refused while the provider says that the page was paid.
- A card reader is asked what became of a payment it gave no answer for. Harbor does that by itself from five minutes on, every few minutes at first and less often later, and once an hour after a day. A reader that is off the network changes nothing. When it does not know the payment, that is never read as "not taken", because a reader may have been reset or exchanged since, and may have begun before Harbor heard of it. The payment is listed for a person, who can let go of it five minutes after the last question to the provider. The provider's notice or that person decides. The reader is asked once more at the moment somebody lets go. "In progress" and "paid" refuse it, and "paid" is recorded. When the reader gives no answer, the person is told so and has to confirm that they let go all the same.
- Any payment without an answer is listed for a person after two days, and a bank payment that is still on its way after ten. A stored way to pay at Adyen is listed after 20 hours, because Adyen cannot be asked about it any more. A payment says two things apart: what happened (`look`), and what a person has to do (`to_do`), with the reference to look for and where. What to do is worked out whenever the payment is read, so nothing else that is said about it can stand in its way. All of them can then be let go in the same way. No run, step of a debt or part of a plan charges the payer by itself after any payment was let go, whichever way it was asked for, until somebody allows it on the page Unpaid. The desk, a card reader, cash and a link stay open to them. If the provider's notice comes late, the money counts and the hold ends. Until it is let go, nothing else is charged, whether by a run, a step of a debt, a page, the desk or another reader. If the money is reported after all, it is recorded and listed again. Once a person allows it, the next night makes one try for all that is due then, even when every step of the debt is over. A debt with no step left is listed as needing a person. So is one that cannot be charged, such as when the card is kept in another account of the club at the provider, with the reason beside it. The list and the charge ask the same question, and no other account is charged instead. A new card is tried the night after.
- Somebody who finds the payment at the provider says so with the provider's number for it (`POST /v1/payments/{id}/found`). Harbor goes on waiting for the notice, keeps the payment on the list and charges nothing else. It cannot be let go or marked as looked at until the number is taken back.
- A payment counts once. When the provider reports it paid a second time under another number, or with another amount, that is written on the payment and listed for a person the same day.
- A provider that took another currency than it was asked for has moved money, so nothing ends that payment by itself and the note about it cannot be marked as looked at. Somebody gives the money back at the provider and says so, and the note stays with the payment.
- A bank that says no on the page changes nothing. The payer can try another card there.
- A run bills a payer who has a page open like everybody else, and does not charge them. That is no debt. Once the page has ended, Harbor charges that bill by itself, once. A try to collect a debt that meets an open page waits in the same way and is not used up.
- Harbor tries one card or account by itself once on a club's day. What follows a try, such as a message or no more access, waits until the try was made and answered. When a bill that had to wait and a step of a debt meet, the first takes that day and the other the next, and neither is lost. On a day a run is at work it charges first. Two runs on one day both charge, unless the first charge did not go through. A person who presses the button is not held to this.
- Before a club or some of its payers go to another system, every page is closed and none is opened for two hours. They cannot go while one is not certain to have ended.
- Staff who take cash or a gift card while a page is open wait up to ten seconds, while the provider closes it. For half an hour after that a payment begun on the page can still come, and until then they need a reason to go on.
- Should a notice still come after the page was given up, it counts. The part that is not owed any more becomes credit, and it is listed that day. The same is true when one page is paid twice: the second payment is recorded on its own and listed to be given back.
- When something else was taken from the payer since the page was opened, a page that is paid after all is listed as well, however much they owe otherwise.
- A payment that names a bill never takes more than that bill has open, and nothing once it is paid. When several people press at once, the first is charged and the others are told so, also when the payer owes something else.
- A payment can say what was owed on the screen of whoever takes it (`owed_minor`), and nothing is taken when that has changed. The same amount within ten minutes is refused until they say that it is meant once more (`again`). When the payment names a bill, an earlier one for that bill or for none counts, and one for another bill does not, so two bills of the same amount are paid one after the other. This holds for every way to pay: on file, cash, check, wire and at a card reader. The button that charges a debt takes nothing within ten minutes of another payment.
- A charge that was saved and leaves later is not sent any more when the bill it is for was paid meanwhile, whatever else is owed.
- A link opened after everything is paid says so and starts nothing.
- No link is made for a payer whom another system still charges.

## Limits

- The price of leaving early is not a day. When it was billed and is called off afterwards, a person gives it back.
- The import and export files hold balances and stored ways to pay. They hold companies and who shares a bill. Invoices and payments from before come in to be looked at and change no balance. The files do not hold gift cards or credit given in Harbor.
- Tax is worked out from the club's own rates. There is no link to a tax service.
