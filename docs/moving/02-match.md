# 2. Match

**Goal:** Harbor knows what every column in your files is.

**Who:** someone who knows your present reports.

**How long:** an hour the first time. Never again after that, as long as the reports keep their headings.

## Before you start

- Put the files in one folder. Leave them as they came: do not rename columns, and do not open and save a CSV in a spreadsheet program, which likes to change dates and drop zeros in front of numbers.
- Have your current system open beside you.

## Do this

1. Open **Move data** and drop all files at once, or a zip of them.
2. Give your current system a short name, such as `old-system`. Use the same name every time. It is how Harbor recognises a member it has seen.
3. For each file, see what Harbor thinks it holds. Correct it if it is wrong. Choose **Do not bring over** for a file you do not need.
4. For each column, look at the example values and see whether the match is right.
5. Answer the questions Harbor could not answer itself. With the invented files there are three: whether a balance is money owed or credit, what the status `Winding Down` means, and what to do with a `Prospect`.
6. Press **Check every row**.

![Matching columns, with values from the files beside each one](images/match.png)

[Matching columns](matching.md) has the details on dates, words and money.

## How to check

The step is done when the latest files went through with no question left. The next time you send the same reports, Harbor does not ask again. A new heading or a new status word is a new question, and the delivery waits until somebody answers it.

## What goes wrong

| | |
| --- | --- |
| **Every birth date is off** | Day and month are swapped. Choose the order under the file. Harbor looks at the dates and asks when it cannot tell |
| **A column of ours is not in the list** | Leave it out. Harbor says which columns stay behind, and you can keep the file |
| **One file holds two things**, such as people and their memberships | Choose what most of it is, and ask for the other as its own report |
| **Harbor says it cannot read a file** | Open it. Some systems write a web page and call it `.xls`. Export it as CSV |

Next: [Check](03-check.md)
