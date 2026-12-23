---
description: Correct the rows Harbor refused in your current system, and give the rest a reason.
who: The person who matched the columns
needs: Files that are matched
also: errors refused rejected rows clean up data quality reasons
---

# 3. Check

At the end every refused row is corrected, or has a reason with a name under it. Harbor never loads a row halfway and never drops one in silence.

1. Look at the counts. If half of the members are missing, stop and ask for the export again.
2. Read the refused rows. Each says the file, the line and what is wrong.
3. Correct it **in your current system**, not in the file. You will export many more times, and a mistake corrected only in the file is back the next day.
4. Export again and send the files again. Rows that have not changed are left alone.
5. When only rows are left that should stay out, open your move and choose **Files**.
6. Beside each group press **Say why**, write the reason, and press **Leave out**.

![Refused rows, grouped by what is wrong, each with its reason](../images/move-refused-light.webp)

A membership that somebody pays for, and that was refused, stands under **Switch** instead, because nobody would be billed for it. [Settle those one by one](who-pays-what.md#nobody-would-be-billed). A refused balance stands on the page of the import and [needs a decision of its own](04-trial.md#a-balance-that-did-not-come-in).

In the invented files two people need you. Abe Nolan has a birth date that does not exist: correct it to 11/12/1986. The agreement of member 1999 belongs to nobody, and its reason is "test account".

## What can go wrong

| What happens | What to do |
| --- | --- |
| Hundreds of rows are refused for one reason. | It is nearly always one wrong match. Go back to [Match](02-match.md). |
| Memberships belong to people who are not on the list. | The export of people was filtered. Ask for everyone. |
| The same person is there twice. | Decide in your current system which one stays. Harbor does not join people by itself. |
| An email address is not valid. | The person comes over without it, with a warning. Ask them at the desk. |

## Next

[Load a copy](04-trial.md)
