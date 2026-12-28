---
description: Switch the club in the morning before you open, and confirm that the old billing has stopped.
who: The person named on the run sheet. One person decides
needs: A run sheet with a name on every line, and about two hours before you open
also: go live cutover launch day switch over
---

# 10. Switch

Switch the club to Harbor with one press. You can [go back](going-back.md) until you close the move. If the power fails in the middle, nothing has changed, and Harbor begins it again by itself.

1. Stop changes in your current system, and **turn its next billing run off**.
2. Open your move, choose **Switch**, and press **Stop the regular updates**.
3. Make the last export. Send it under **Your data**, and say that it is the last one when you load it.
4. Read [the readiness checks](#readiness-checks). Each says **Passed**, or a person has skipped it with a reason.
5. Settle what the page lists under [Billing differences](who-pays-what.md).
6. Press **Switch**, then **Switch now**. Harbor asks you to sign in again if the last time was more than ten minutes ago.
7. Do the desk checks on the [run sheet](run-sheet.md): look three members up, let one in, change a phone number, compare what three people owe.
8. Open the doors.

![Before the switch: which readiness checks are still open, and what Harbor saw for each](../images/move-switch-light.webp)

From here on your staff [let people in at the front desk](../desk/let-somebody-in.md) in Harbor. A door that opens by itself is a question of its own. [Settle it](questions.md#doors) before you choose a date.

## Stop the old billing, then let Harbor charge

Harbor charges nobody until your current system has stopped and one more export agrees. Begin on the same day.

1. Press **Payers to stop in the old system**. The list names everyone who pays, also a company or a second person who pays a part.
2. In your current system, stop the billing of each. Take out planned runs, retries and payment links too. Do not end their memberships there, because Harbor would read that as the end of the membership.
3. Press **Confirm billing has stopped**, then **I have checked, they are off**.
4. Make one more complete export **after that**, and send it. It has whatever changed there until the end: a price, a freeze, somebody who left.
5. Settle what the page still lists, then press **Start charging in Harbor**. If your files do not say when they were made, Harbor asks you for the day and the time. Here you also choose whether Harbor bills the club by itself after the first run.

![The payers to take off the old billing, and what each of them pays for](../images/move-off-light.webp)

## Unbilled days

A bill that falls due around the switch may be made by both systems, or by neither. Harbor lists the days it knows of no bill for, and those your last export says were billed there already.

1. Look each one up in your current system.
2. Press **Choose who bills**, and choose whether your current system billed it or Harbor should.
3. If several people share the bill, tick those who were billed. The others stay under **Open shares of bills** until you bill or waive each of them.

## Readiness checks

| Check | It has passed when |
| --- | --- |
| **Data comparison** | The last export is in, and rows and money are the same on both sides |
| **Billing comparison** | Two months in a row have no difference without a reason |
| **Payment methods** | Everyone who pays is matched with the payment provider, pays by invoice, or is exempt, each by name |
| **Desk staff ready** | Everyone on the list is marked as trained and has signed in |
| **Rehearsal** | A rehearsal went there and back |

A person who may manage settings can press **Skip** and write why. It stays in the activity log. Skipping **Payment methods** does not let Harbor charge anyone: when you press **Start charging in Harbor**, Harbor looks at every payer again, and refuses until each open one is settled or taken on by name. [Moving payments](payments.md) says how.

Plans without a [price for new members](08-prices.md) are named here too. They do not stop the switch.

## Decide whether to stay

On the first evening, decide together whether to stay or to go back. Going back is easiest then, because the list of changes is still short.

## Troubleshooting

| What it says | What to do |
| --- | --- |
| This club cannot switch yet. | The page names the check that is open. |
| The regular imports for this club still run. | Press **Stop the regular updates**. |
| No file says who shares a bill. | Send a file that says it, or open the last import and press [Nobody shares a bill](who-pays-what.md#say-who-shares-a-bill). |
| One balance did not come in. | Import it again corrected, or open the last import and [decide about it](04-trial.md#a-balance-that-did-not-come-in). Skipping a check does not pass this over. |
| Harbor and the files do not agree. | Stop, and find out why. You can switch tomorrow. |
| 3 things about their payments are still to be looked at. | Press **See them**, and [settle each](payments.md#proving-it). |
| It stands still. | Harbor begins it again by itself, twice, within ten minutes each, or within an hour on a server that many teams share. Until it is done your current system goes on. Harbor asks everything again that it asked when you pressed **Switch**, and stops if something is open by then. If Harbor gives up, the start page and the switch say why. Press **Go on**. |
| There are 212 payers on the list now, not 210. | A payer was added. Open the list again, and go through what is new. |
| This list is from Monday, before billing stopped there. | The last export is older than your **Confirm billing has stopped**. Make a new one, and send it. |

If one member is wrong after the switch, correct them in Harbor. If all members are wrong in the same way, go back.

## Next steps

[Close the move](11-close.md)
