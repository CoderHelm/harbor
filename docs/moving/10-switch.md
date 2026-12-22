# 10. Switch

**Goal:** Harbor runs the club when the doors open.

**Who:** the person named on the run sheet. One person decides.

**How long:** about two hours before you open.

## Before you start

Harbor asks five questions, and answers them from its own data:

| | It is open when |
| --- | --- |
| **The data agrees** | The last export is in, and rows and money are the same on both sides |
| **Billing matches** | Two months in a row have no unexplained difference |
| **Every payer can be charged** | Everyone who pays, also a part of a bill, is matched with the payment provider, pays by invoice, or is excused by name |
| **Desk staff are trained and signed in** | Everyone on the list is marked as trained and has signed in |
| **Going back was rehearsed** | A rehearsal went there and back |

Somebody with the right to manage settings can let a club pass without one of them, and has to write why. It stays in the activity log. Think of it as a door with an alarm: it opens, and everyone hears it.

**Who shares a bill** has to be known as well, and nobody can pass over that. After the switch, files no longer change who pays, so a parent or a company who is missing by then would pay nothing, and somebody else would pay for them. Harbor stops the switch until one of these is true:

- the files say who pays how much, in `membership_payers.csv`
- somebody wrote under the last import that nobody shares a bill

If payments or invoices show more than one payer, only the file counts. Harbor names those memberships. It asks again at the moment of the switch, and once more before it charges anybody.

**Who pays how much has to be the same on both sides** as well. Harbor compares the payers, the price, the currency, the freezes and the end of every membership with your last complete import, from the first day that is not billed yet. This matters most for an export that comes after the switch: it changes nothing here. A second payer who is only in that file would pay nothing, and a price that was raised there last week would be charged as it was.

Harbor lists each one under **Who pays how much is not the same**. Beside each other stand what the import asks of everybody, from its own price, and what Harbor would charge. The cause is named: who pays, the price, the currency, the first day, a freeze that only one side has, or an end that only one side has. **Ends only in Harbor** means that your current system would go on charging after that day. The list names the import it was compared with and its day. If a newer one was only checked, or holds only what changed, the list says that too, because it was not compared.

For each membership, do one of these:

- **Change who pays.** The link leads to the member. Open the membership there and press **Share the bill** to add a second payer, change a part or end one.
- **Change the price** on the membership, from the first day that is not billed.
- **Freeze or end it** on the member's page when the import is right about that.
- Tick **Harbor is right** and say why. You can tick several that differ for the same cause and answer them together. Each is kept by itself with your name, and Harbor asks again when either side changes. Only a person can say this, never a program with a key.

**Nobody would be billed** stands beside a membership that is not in Harbor, because its rows were refused: no last day billed, a price that cannot be read, a plan that is not there, no plan at all beside a price, no payer, or two rows for one membership that differ in the payer, the price, the state or the dates. A row you left out in the matching, by a word such as "Former", is on the list too when it has a price and no last day that has passed. Your current system is paid for it, and after the switch nobody would be. The list has the name, the plan, the price and the line in your file.

- **Correct the file and load it again.** When many have one cause, the list says so above. That is most likely one thing to correct.
- **Say why nobody pays**, for what should stay out. That is one membership at a time.

Until each is corrected or has a reason, the club cannot switch, and Harbor charges nobody. A membership that is free or has ended is not on the list. One whose row is too broken to tell counts as paid.

Above the list Harbor counts what each word left out, such as "214 rows were left out because membership status is Former, and 80 of them have a price". If 80 former members still pay, look again at the matching.

**The last import has to be a complete one.** When a delivery with only changes came after it, the switch waits until you send a complete export.

A membership that your last import does not have at all is listed too, because Harbor would charge for it. One that ended in Harbor before the first day that is not billed is no question.

**Prices for new members** are no question here. If a plan still has no published price, Harbor names it beside the switch, and you can switch all the same. Until it has one, nobody can join on that plan. [Set the prices](08-prices.md).

> **Not joined yet.** The third question needs what the payment part of Harbor finds out. Until your version has it, that question stays shut, and can only be passed over with a reason. Do not pass over it with real cards.

> **Not built yet.** Harbor does not run doors. What opens them today has to go on working after the switch. [Find that out](questions.md#what-opens-the-doors) before you choose a date.

## Do this

1. Print the [run sheet](run-sheet.md), or take the one under **Switch**, which has your names and times.
2. Stop changes in your current system, and **turn its next billing run off**.
3. Press **Stop the regular updates**.
4. Make the last export. Send it, and say that it is the last one for this club.
5. Read the five questions. All of them say yes, or somebody has written why not. Harbor also has nothing open about shared bills.
6. Press **Switch**. If you signed in more than ten minutes ago, Harbor asks you to do it again. It takes a few seconds. If the power fails in the middle, nothing has changed, and you can press again.
7. Do the desk checks on the sheet: look three members up, let one in at the door, change a phone number, compare what three people owe.
8. Open the doors.
9. Before the next billing day, stop your current system from collecting from the payers. Do not end their memberships there: Harbor would take that for the end of the membership, and ask you about each. Harbor has the list under **Take them off the old billing**. It names everyone who pays, also a second person or a company who pays a part of a bill. Work through it, then press **They are all off**.
10. Make one more complete export and send it. It has to be made after you pressed that. Whatever somebody changed there until the end is in it: a price, a freeze, a member who left. An older one can be looked at, but Harbor does not start charging by it.
11. Settle what the page still lists, then press **Let Harbor charge them**. **Until then Harbor charges nobody.** When your files do not say when they were made, Harbor asks you for the day and the time.

![The switch, with its five questions](images/switch.png)

## How to check

The club says **Run by Harbor**. A member's page lets you change a phone number. The first line of the activity log is your switch.

## What goes wrong

| | |
| --- | --- |
| **A question says no** | The page says why, and leads you to where it is dealt with |
| **"This list is from Monday, before billing stopped there"** | The last export is older than your **They are all off**. Make a new one and send it |
| **The last export refuses new rows** | Stop. Find out why. You can switch tomorrow |
| **You find a mistake at half past six** | One member: correct it in Harbor. Everybody: [go back](going-back.md) |
| **An export of the old system still arrives** | It changes nothing here. Harbor lists it, so that you see somebody is still working there |

## Days to settle

A bill that falls due around the switch may be made by both systems, or by neither. Harbor lists the days it knows no bill for, under **Days to settle**. Look each one up in your current system and say who bills it.

The export you bring after the old billing stopped can show that your current system has billed some of these days after all, or days ahead. Harbor says so beside them and asks again, also when you answered before.

When several people share the bill, tick those who were billed there. Harbor keeps the others under **Parts of bills still open**, by name and amount. Each stays there until you press **Bill it in Harbor** or **Let it go** and say why. The move cannot be closed before that.

## In the evening

Sit down together and decide to stay or to go back. Going back is easiest on the first evening, because the list of changes is short. If you do, follow [Going back](going-back.md) to the end: billing in your current system is still off, and has to be turned on again after the paid through dates are set.

Next: [Close](11-close.md)
