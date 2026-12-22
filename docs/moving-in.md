# Moving your data in

Send the spreadsheets your old system exports, as they are. Harbor works out what the columns mean, you correct it, and nothing is saved until every row has been read and you say so.

This page is the walk through. [How a move goes](spec/05-moving-your-data.md) is the plan around it, from the first test to the day you switch.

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

Open **Move data** and drop the files. They are read, and nothing is saved.

![The place to drop files, which says that files are checked first and nothing is saved until you say so](../site/static/shots/drop-wide-light.webp)

## 2. Match

Harbor guesses what each file holds and what each column is, from its heading. Beside every column are the first values found in it, so a wrong guess is easy to see.

![Columns of a member list, each with sample values and what Harbor takes it to be](../site/static/shots/match-members-wide-light.webp)

- Put right what is wrong. Choose **Not brought over** for a column you do not need.
- A file you do not want at all is set to **Do not bring over**.
- Dates such as 03/04/2030 can mean two things. When the file itself proves the order, Harbor says so. When it does not, you choose.

Next to the files are the questions they cannot answer: what you call the old system, your currency, and whether a balance of 50.00 is owed or in credit. If your system uses a word Harbor does not know, such as a status called "Winter pause", it asks what the word means and how many rows use it. A word that is not settled is refused, and never guessed.

![Questions about the old system, time zone, currency, the meaning of a balance and an unknown status](../site/static/shots/match-questions-wide-light.webp)

A few real people from your files are shown as they will look in Harbor. Check two or three you know.

![A person from the files, as they will look in Harbor](../site/static/shots/match-example-wide-light.webp)

Use the same name for the old system every time. It is how Harbor recognizes what it has seen before.

## 3. Check

Press **Check every row**. Every row is read, and every link between the files. Then Harbor says how many rows are new, how many changed, and how many are refused, with a reason, the file and the line for each.

![Refused rows, each with a reason, the file it came from and the line](../site/static/shots/refused-wide-light.webp)

A bad row never holds up a good one. Fix refused rows in your old system and export again, or load the rest now. The list can be downloaded as a spreadsheet to hand to someone.

## 4. Load

Press **Load**. You can close the page while it works. If the load is cut off, it carries on from where it was.

## 5. Prove

When it is done, Harbor compares what it holds with your files, row by row, and adds up the money by club and currency on both sides.

![Membership prices and balances for each club, in the files and in Harbor, all agreeing](../site/static/shots/proof-wide-light.webp)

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

If you would rather write Harbor's own files, `harbor import template <folder>` makes blank ones, and the [import format](import-format-v1.md) describes every column. See [commands](commands.md) for the rest.
