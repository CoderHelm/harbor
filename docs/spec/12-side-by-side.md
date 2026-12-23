# 12. Two systems side by side

> This page is the design. Today Harbor follows another system one way, and a person confirms that its billing has stopped. Here a club uses both for some weeks: staff see the same data in each, and a member pays in one.

## The rules

1. **Everything has one owner.** Only the owner's side may change a thing. The other side shows it. Nothing is ever merged from two sides.
2. **A payer at a club is charged by one system, for everything there.** The unit is the payer, never a month or a membership. If the old system bills a payer for several clubs together, those clubs change hands together.
3. **When in doubt, nobody charges.** A late payment can be made good. A double one has already hurt somebody. Whoever waits is listed with the days and the amount.
4. **Harbor charges only while it can see.** It stops for a payer whose data is too old, and for a whole club when nobody can prove that the provider's notices arrive.

## Who owns what

`platform.run_by` and `platform.person_here` stay the only record. `person_here` gets an area and a runner, so that one payer can also stay with the old system in a club that Harbor runs.

| Area | How it is split |
| --- | --- |
| People | By club, and contact details apart from the rest: Harbor can own those early, because members sign in there. Only the owner joins two records of one person |
| Memberships | By club. Prices, freezes and ends come from the owner, whoever charges |
| Payments and debts | By payer and club. A membership may not get a payer whom the other side charges |
| Classes | By club and type of class. The owner sells every place. A booking made on the other side is a request until the owner says yes |

## Writing back

- **One way is the default.** Writing back is switched on for each area, and first only shows what it would write.
- **Every write is saved before it is sent**, with the value it replaces and a reference that is never used again. Writes about one record go one after the other. **Look, write, look again.** The adapter reads the record first and stops if it is not what Harbor expects. After a lost answer it looks before it tries again. What cannot be looked up is never repeated by itself: a person decides.
- **Our own write comes back in the next delivery.** The same value is an echo. The value from before, in data read before the write, is an old copy and waits. Anything else is a change on the wrong side. It is shown, and a person sends it to the owner as a request or puts it back. Harbor's value is never overwritten in silence, and neither is theirs.
- **An adapter says what it can do:** what it can write, look up and undo, and how often it may be asked. **A system that does not say how old its data is gets no writing back and no handover**, because an hour old copy would look like news. What it says is tried first: a test change has to come back in newer data, and its clock may be ahead of ours, so that much is taken off. A payer is also not handed over where a step is missing, such as showing that billing is off. There, only the whole club switches, and a person confirms it. Harbor ships only a pretend system, which fails in every way we could think of.
- **What Harbor takes is written there as paid elsewhere**, with the provider's reference, and never as a charge. Refunds and returned payments follow, each once and after the payment they belong to. **While the other system charges the payer, a person writes a returned payment there**: written two times by a lost answer, it would be charged two times. Reports count a payment only where it was taken. Try this with one test payer first: many systems lock out or cancel a member they do not bill, and the old one may still open the doors.
- Writes leave through files, as payments do, by a function that cannot reach the database, or by the command line tool where the old system lets in only one address. The key that writes is not the key that reads.

## Handing a payer over

| State | It is left when | Who may charge |
| --- | --- | --- |
| `asked` | Nothing about the payer is open: no unsent write, no disagreement, no hold | The old owner |
| `stopping` | The old owner was told to stop the next run, retries, installments and payment links | **Nobody**, from here on. The old owner still can until it has stopped |
| `proving` | Data read **after** the stop shows that it is off. An answer of "done" is not proof | Nobody |
| `quiet` | Every charge of the old owner has a result, and the time in which its next batch could still arrive has passed | Nobody |
| `counting` | The days it billed, open bills, credit and installments are recorded, and both sides owe the same to the cent | Nobody |
| `released` | One transaction checks all of this again and sets the first day | The new owner |

- **Both directions are the same.** Going back, Harbor stops itself in one transaction and waits for the results of its own charges. The paid through dates are written and read back **before** the old system is switched on. If that last answer is lost, Harbor still charges nobody.
- **The member does not notice.** Until `released`, doors and bookings go on as they were, and no reminder, fee or other step for a debt begins. Days that wait are not late.
- A handover may be left before `released`. That is a handover to the first owner, with the same proof. After a day without progress a handover is on the overview and in the daily message, with the days that wait. **Days nobody has billed are a list of their own**, worked out from the bills of both systems, so that a hole between two bills shows too, also long after a handover. Both stay there until somebody deals with them.
- The first day is the day after the last one billed, and by default a period of the old system ends there. Days are kept once in `billed_days`, whoever billed them, and the database refuses a second time. **Debts change hands too.** The new owner collects them. A payment that a bank takes back later belongs to whoever took it, is written to both, and is collected by the owner of that day.

## Accepted, but not trusted

Somebody can still press a button in the old system. **The payment provider cannot tell that two systems charge for the same month.** To it they are two payments with two references. **One gap stays.** If both systems charge within the same moments, no notice has arrived yet and both succeed. The proof that the old one stopped is what prevents this. The notices only find it.

- Both systems must use the same provider account, and Harbor must receive the notices for all of it, for every club that shares it. **Silence proves nothing**, because a quiet club may have no payments. Harbor counts as able to see only after a notice it can check: a test notice it asked the provider for, or the one for a charge it knows of. The proof is renewed every day and before each run. Without one Harbor charges nobody there, raises an alarm, and the screen says since when nothing was heard.
- **Before each charge** Harbor looks for anything the other side took or began for this payer since the handover. If there is something, the payer is held. A charge that fits no payer, or more than one, holds everyone it could be.
- **Afterwards**, a charge by the other side stops the payer at once. A person sees both payments and may refund Harbor's with one button. Harbor never refunds by itself. A payment made there in person stops nobody only when it says what it was for and Harbor will not bill that. If it could be dues or an open bill, or does not say, a person looks before Harbor's next charge.

## Proved by

Random charges, handovers both ways, crashes at every step, and late, repeated and reordered notices, run against the pretend system. Afterwards no day is billed twice, no day of a live membership is unbilled without being listed, and once everything has settled both sides owe the same. A second test lets staff press the button there, and checks that every double payment is found and that the payer is held.
