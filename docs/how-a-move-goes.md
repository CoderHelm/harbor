---
description: The steps from the first test to the day you switch, and how to go back.
also: migrate migration switch cutover plan steps transfer old system
---

# How migration works

You try everything on a copy first, and you switch one club at a time. Nothing on the last day is done for the first time.

Your current system keeps running until you switch. Nothing in it is changed.

## Migration steps

1. **Export.** Get the files out of your current system: members, memberships and balances. [Import data](moving-in.md) says which.
2. **Try it.** Load them into a test copy of Harbor. A row that does not fit is refused with a reason, and the good ones load.
3. **Look.** Ask your staff to open twenty members they know well, in both systems. They should agree on every one.
4. **Keep it current.** Export and load again as often as you like. Only what changed is loaded.
5. **Compare the bills.** Harbor works out a month without charging anybody, and you compare it with your current system. Do this until two months in a row have no difference you cannot explain.
6. **Practice the switch.** Do all of it on the test copy, and go back once too. Now you know how long it takes.
7. **Set up the schedule.** The files bring people, memberships and balances. Make the [weekly plan](schedule/weekly-plan.md) in Harbor.
8. **Switch one club.** Stop changes in the old system, load the last files, read the proof, and open.
9. **Keep the old system readable** until a full month of bills has closed.

Begin with your smallest or newest club. Never switch in the middle of a billing run.

## Responsibilities

| Who | What |
| --- | --- |
| Somebody who knows your current system | Gets the files out |
| Front desk and member services | Look at the members they know |
| Finance | Compares the bills, and says when it is right |
| Somebody who looks after your computers | Runs the test copy |

## How totals are checked

After each load Harbor counts. The rows in your files must equal the rows loaded and the rows refused, and the money must be the same for each club. If it is not, it says where.

Leave card numbers out of the files. Harbor refuses a payment method or a note that holds one. Your payment provider keeps the cards, and Harbor holds only the provider's reference.

## Return to your old system

Take [your members, memberships and balances out as plain files](taking-data-out.md), with what was changed in Harbor since the switch, and bring your old system up to date from them. Try this once while you practice.

## Related pages

- [Import data](moving-in.md), press by press
- [Moving your data](spec/05-moving-your-data.md), for the person who builds it
