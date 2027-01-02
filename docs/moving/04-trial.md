---
description: Load a copy of your club, and see that every row and all the money agree with your files.
who: Whoever runs the move
needs: A check that shows the numbers you expect
also: load test import proof totals compare reconcile
---

# 4. Trial load

Load a copy of your club into Harbor and compare it with your files. Your staff go on working in your current system. Harbor sends the members nothing and charges nobody.

1. Under the import, press **Load**. You can close the page.
2. Read whether every row is accounted for. Harbor counts what it was sent, what it saved and what it refused.
3. Compare the money of each club, in your files and in Harbor.
4. Compare the same sums with a report of your current system that you did **not** send. This finds what the files themselves left out.
5. Open five people you know.

![After a load: two memberships did not come in, every other row is accounted for, and its money agrees](../images/move-trial-light.webp)

The step is done when every row that came in is accounted for and its money is the same on both sides for this club. What was refused is a matter of the step before. Another club's trouble does not hold this one up.

## Troubleshooting

| What happens | What to do |
| --- | --- |
| It says that memberships **did not come in**. | Harbor bills nobody for them. Their price, and what is owed by whoever pays, stand beside it, and they are in no sum on the page. Put the rows right in your current system's export and send the files again, or press **Decide** and say why nobody pays. The club cannot switch before each has an answer. |
| It says that a **balance did not come in**. | The club cannot switch before somebody decides about each one, and Harbor charges nobody whose credit may be missing. [Decide about it](#a-balance-that-did-not-come-in). |
| The money is off by a round factor. | A price a year was read as a price a month. Look at how often it is billed under [Match](02-match.md). |
| It says that rows are in **another currency** than the club charges in. | Nothing is loaded yet. Look one of them up in your current system. If the currency is right, tick it and load. If not, put the column right under [Match](02-match.md), or send other files. Harbor asks once for each club and currency. |
| The balances have the wrong sign. | Owed and in credit were swapped. Change the answer under Match, and load again. |
| Memberships are refused because of the last billed day. | Harbor bills nobody whose last billed day it does not know. Ask for [that column](matching.md#the-last-day-already-billed), and send the files again. |
| There is a list called **Never billed**. | These began long ago, and your files say that nobody was ever billed for them. Look each one up in your current system. If it is right, tick it and sign. If not, send the last billed day. |
| The load stopped halfway. | Press **Carry on**. It goes on where it was and saves nothing twice. |
| You loaded the wrong files. | Send the right ones. They correct what is there. |

## A balance that did not come in

A lost credit would charge somebody too much on the first day, and nobody would ask for a lost debt. So the club cannot switch before each one has an answer. Until then Harbor does not charge anybody whose credit may be missing.

![A balance that did not come in, with the amount as it is in the file, the line and the cause](../images/move-balances-light.webp)

Press **Decide** beside it, choose one and say why. It is kept with your name, and needs a sign in from the last ten minutes.

| Choose | When |
| --- | --- |
| **Import again** | It can be put right in your current system or in the file. The club waits until it has come in. |
| **Enter manually** | You know the amount. It becomes the opening balance of this payer. |
| **Leave out** | The money is not owed, or was settled elsewhere. |

If the next export says another amount for it, Harbor asks again.

At a club Harbor charges already, nothing waits for this. The import still names the payer and the amount. Give a credit to the member in Harbor, or they pay too much.

## Next steps

[Compare members you know](05-look.md)
