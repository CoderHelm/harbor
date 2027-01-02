---
description: Correct the rows Harbor refused in your current system, and give the rest a reason.
who: The person who matched the columns
needs: Files that are matched
also: errors refused rejected rows clean up data quality reasons
---

# 3. Check

Correct the rows Harbor refused, or give each a reason, which is kept with your name. Harbor never loads part of a row, and lists every row it leaves out.

1. Look at the counts. If half of the members are missing, stop and ask for the export again.
2. Read the refused rows. Each says the file, the line and what is wrong.
3. Correct it **in your current system**, not in the file. You will export many more times, and a mistake corrected only in the file is back the next day.
4. Export again and send the files again. Rows that have not changed are left alone.
5. When only rows are left that should stay out, open your move and choose **Your data**.
6. Beside each group press **Add reason**, write the reason, and press **Leave out**.

![Refused rows, grouped by what is wrong, each with its reason](../images/move-refused-light.webp)

A membership that somebody pays for, and that was refused, stands under **Switch** instead, because neither system would bill it. [Settle those one by one](who-pays-what.md#billed-by-neither-system). A refused balance stands on the page of the import and [needs a decision of its own](04-trial.md#a-balance-that-did-not-come-in).

In the invented files two rows need a decision. Abe Nolan has a birth date that does not exist: correct it to 11/12/1986. The agreement of member 1999 belongs to nobody, and its reason is "test account".

With several clubs, each has its own list. A row holds up the clubs it is about: the club it names, and every other club where the same person pays. A reason counts for the rows you were shown, not for those of another club.

## Troubleshooting

| What happens | What to do |
| --- | --- |
| Hundreds of rows are refused for one reason. | It is nearly always one wrong match. Go back to [Match](02-match.md). |
| Memberships belong to people who are not on the list. | The export of people was filtered. Ask for everyone. |
| The same person is there twice. | Decide in your current system which one stays. Harbor does not join people by itself. |
| New memberships stay out. | Harbor charges this club already, so a person decides about each one that costs something. Open the import and answer under **New memberships Harbor would charge for**. When one may be a membership Harbor has under another number, it shows both. |
| A change of price or terms stays out. | Harbor charges this membership already, so a person decides. Open the import and answer under **Changes to what Harbor charges**. Until then the old terms stay and are billed. A new price holds from the first day that Harbor has not billed. |
| A new payer, plan or club stays out. | Harbor billed this membership already, and a file says these once for all days. Open the import, look under **Changes to make in Harbor** and make the change with the member, from the day it should begin. |
| The last billed day is missing, or earlier than the one Harbor has. | The row stays out, because days could be billed twice. Correct the day in the export, or write `never` when nobody was billed for it yet. If your system can't export the day and the member is listed in Months not billed, choose **Add last billed day** there. Later files can then leave it empty. If days were given back, give the member a credit in Harbor. |
| Every club waits for a few rows. | They name no club, or one that is not in the files. Write the club in your current system and export again. If they should stay out, one reason counts for all clubs. |
| An email address is not valid. | The person comes over without it, with a warning. Ask them at the desk. |

## Next steps

[Load a copy](04-trial.md)
