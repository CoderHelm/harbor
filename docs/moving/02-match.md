---
description: Send the exports and tell Harbor what each column is. It remembers your answers.
who: Somebody who knows your present reports
needs: The exports, as they came, and your current system open beside you
also: columns mapping headings import upload fields
---

# 2. Match

At the end Harbor knows what every column in your files is. You do this once. The next time you send the same reports it does not ask again.

1. Open **Settings**, then **Move data**, and drop all the files at once, or a zip of them.
2. Give your current system a short name, such as `old-system`. Use the same one every time: it is how Harbor recognises a member it has seen.
3. For each file, look at what Harbor thinks it holds. Choose **Do not bring over** for one you do not need.
4. For each column, compare the match with the values beside it.
5. Answer the questions that the files leave open, such as whether a balance is owed or in credit.
6. Press **Check every row**.

![Matching a file: each column of the export with its first values, and what Harbor thinks it is](../images/move-match-light.webp)

[Dates, words and money](matching.md) helps when a match looks odd. A new heading or a new status word in a later export is a new question, and that delivery waits until somebody answers it.

## What can go wrong

| What happens | What to do |
| --- | --- |
| Every birth date is off. | Day and month are swapped. Choose the order under the file. |
| A column of yours is not in the list. | Leave it out and keep the file. Harbor names the columns that stay behind. |
| One file holds people and their memberships. | Choose what most of it is, and ask for the other as a report of its own. |
| Harbor cannot read a file. | Open it. Some systems write a web page and call it `.xls`. Export it as CSV. |
| Numbers have lost the zeros in front. | A spreadsheet program did that when it saved the file. Send the export as it came. |

## Next

[Check what was refused](03-check.md)
