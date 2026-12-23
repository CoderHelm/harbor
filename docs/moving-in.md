---
who: Administrator, or a role that may move data in
needs: The files your current system exports
also: import upload migrate spreadsheet excel csv switch
---

# Bring your data in

At the end your members, families, memberships and balances are in Harbor, and you have seen that every row and every amount is accounted for. Send the spreadsheets your current system exports, as they are. Harbor works out what the columns mean, you correct it, and nothing is saved until every row has been read and you say so.

This page is the walk through. [How a move goes](how-a-move-goes.md) is the plan around it, from the first test to the day you switch.

## What to export

Look for an export or report of each of these. One file can hold several of them.

| What | Good to have in it |
| --- | --- |
| People | A member number, first and last name, birth date, email, phone, home club, family number, the parent's member number |
| Memberships | Member number, plan, status, start and end dates, price, who pays, freeze dates |
| Balances | Member number, club, what they owe |
| Notes | Member number, the note, who wrote it, when |
| Plans and clubs | Only if you have them. Harbor can make both from the names it finds in the other files |

- Excel (`.xlsx`, `.xlsm`, `.xls`, `.xlsb`), OpenDocument (`.ods`) and text (`.csv`, `.tsv`, `.txt`) all work, and so does one zip of them.
- Do not tidy the files up first. A title above the headings, semicolons instead of commas, several sheets in one file and older text encodings are all understood.
- Up to 150 MB for one move, zipped or not.
- **Leave out card numbers, bank account numbers and passwords.** Harbor hides them on screen, and refuses a payment method or a note that holds a card number.

## 1. Send

Open **Settings**, then **Move data**, and drop the files. They are read, and nothing is saved.

## 2. Match

Harbor guesses what each file holds and what each column is, from its heading. Beside every column are the first values found in it, so a wrong guess is easy to see.

![Matching a file: each column of the export with its first values, and what Harbor thinks it is](images/match-light.webp)

- Put right what is wrong. Choose **Not brought over** for a column you do not need.
- A file you do not want at all is set to **Do not bring over**.
- Dates such as 03/04/2030 can mean two things. When the file itself proves the order, Harbor says so. When it does not, you choose.

Next to the files are the questions they cannot answer: what you call the old system, your currency, and whether a balance of 50.00 is owed or in credit. If your system uses a word Harbor does not know, such as a status called "Winter pause", it asks what the word means and how many rows use it. A word that is not settled is refused, and never guessed.

A few real people from your files are shown as they will look in Harbor. Check two or three you know.

Use the same name for the old system every time. It is how Harbor recognizes what it has seen before.

## 3. Check

Press **Check every row**. Every row is read, and every link between the files. Then Harbor says how many rows are new, how many changed, and how many are refused, with a reason, the file and the line for each.

A bad row never holds up a good one. Fix refused rows in your current system and export again, or load the rest now. The list can be downloaded as a spreadsheet to hand to someone.

## 4. Load

Press **Load**. You can close the page while it works. If the load is cut off, it carries on from where it was.

Some rows decide who can sign in and act for whom:

- rights over another person
- an email for somebody who holds such rights
- another birth date, and whatever makes an adult of a child, or a child of somebody who can sign in or whom somebody holds rights over

**Whoever sent the files decides about these.** If that is you, and you may edit members at every club, Harbor asks you to sign in again and then loads them. The history of everybody concerned says that you allowed it.

If somebody else or a script sent the files, or matched them, everything but these rows is loaded. They wait on this page under **For a person to allow**. Open the people, tick what is right, and press **Allow** or **Leave out**.

A right can wait in your own load too. That is when whoever gets it has an email in Harbor that a script brought and that is not in your files. The row names the email. Allowing the right says that the email is theirs.

**Emails and rights that a script brought** open nothing for others until somebody at the club confirms them. **Members**, **Emails and rights** lists everybody who acts or pays for others with one. Tick those you know, press **Confirm**, and say how you know. Loading the files of your old system with the same emails and rights in them does this for all of them. An export of Harbor does not when you load it into the same Harbor again, because it holds what the script brought too. Loaded by a person into a new Harbor, an export does confirm the rights and emails in it, so check them before you load.

A file that is not the one that was checked is refused. Send it again.

## 5. Prove

When it is done, Harbor compares what it holds with your files, row by row, and adds up the money by club and currency on both sides.

![An import after loading: every row accounted for, and the money of each club in the files and in Harbor](images/proof-light.webp)

If anything is missing, this page says exactly what.

## Do it again

Send a newer export whenever you like. Your answers are remembered, only what changed is loaded, and a file that has not changed does nothing.

- **Work done in Harbor is kept.** If staff changed a record since it was loaded, a new import leaves it alone and says so. Replacing it is a box you tick.
- **Nothing is deleted.** A row that is gone from a newer file is reported.

## Without the screens

Match the files once on screen, then save the answers beside the next export as `mapping.json`. From then on the whole move can run from a script:

```sh
curl -H "X-Api-Key: $HARBOR_KEY" \
  https://harbor.example.com/v1/imports/$IMPORT/mapping.json > exports/mapping.json
harbor import run exports
```

The rows that decide who can sign in and act for whom [wait for a person](#4-load), whether a script uses the API or `harbor import run`. The command says how many. If you looked at the files yourself, `harbor import run exports --allow-rights` loads them too. Leave that out of anything that runs by itself.

If you would rather write Harbor's own files, `harbor import template <folder>` makes blank ones, and the [import format](import-format-v1.md) describes every column. See [commands](commands.md) for the rest.
