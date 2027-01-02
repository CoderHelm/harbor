---
who: Administrator, or a role that may move data in
needs: The files your current system exports
also: import upload migrate spreadsheet excel csv switch
---

# Import data

An import brings your members, families, memberships and balances into Harbor, and shows you that every row and every amount is accounted for. Send the spreadsheets your current system exports, as they are. Harbor works out what the columns mean, you correct it, and nothing is saved until every row has been read and you say so.

This page is the walk through. [How migration works](moving/README.md) is the plan around it, from the first test to the day you switch.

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

![Matching a file: each column of the export with its first values, and what Harbor thinks it is](images/match-wide-light.webp)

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

Press **Load**. You can close the page while it works. If the check or the load is cut off, Harbor begins it again by itself within half an hour, or within two hours on a server that many teams share, and a load carries on from where it was. If it is cut off three times in a row, Harbor says so and you can press the button again.

## 5. Prove

When it is done, Harbor compares what it holds with your files, row by row, and adds up the money by club and currency on both sides.

![An import after loading: every row accounted for, and the money of each club in the files and in Harbor](images/proof-wide-light.webp)

If anything is missing, this page says exactly what.

## 6. Set the prices for new members

A plan is sold at a published price and nothing else. So that you can sell on your first morning, the load writes a draft price for each plan at each club that has members and no published price.

Open **Products**, **Prices**, **New members**, or follow the link on the page of the import. For each plan you see

- the price, and where it comes from. It is what at least two of the last five people to join in the last 180 days pay, or else what most members pay
- how many members pay something else, and by how much.

Change what is wrong, leave out a plan you stopped selling, and publish the rest together. Publishing is your approval, so a price you changed yourself needs somebody else to approve it.

**Members who came along keep the price they pay**, whatever you publish here.

A plan nobody is on has no number to start from. The page names it, and you write its price yourself.

## Import again

Send a newer export whenever you like. Your answers are remembered, only what changed is loaded, and a file that has not changed does nothing.

- **Work done in Harbor is kept.** If staff changed a record since it was loaded, a new import leaves it alone and says so. Replacing it is a box you tick.
- **Prices for new members** follow a newer file only while nobody has touched them. One that somebody changed, approved, published or left out stays as it is.
- **Nothing is deleted.** A row that is gone from a newer file is reported.

## Import from a script

Match the files once on screen, then save the answers beside the next export as `mapping.json`. From then on the whole move can run from a script:

```sh
curl -H "X-Api-Key: $HARBOR_KEY" \
  https://harbor.example.com/v1/imports/$IMPORT/mapping.json > exports/mapping.json
harbor import run exports
```

If you would rather write Harbor's own files, `harbor import template <folder>` makes blank ones, and the [import format](import-format-v1.md) describes every column. See [commands](commands.md) for the rest.
