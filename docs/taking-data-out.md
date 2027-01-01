---
who: Administrator, or a role that may take a copy of everything
also: export download copy leave csv zip lock in
---

# Export data

Harbor writes your clubs, people, families, plans, memberships, balances and notes into the same plain files it reads. There is no form to fill in and nobody to ask.

## Export from Harbor

Open **Settings**, then **Move data**, and choose **Make a copy**. When it is written, download the zip. Beside the button Harbor says how many rows it holds and how large it is. Harbor deletes it within about a day.

You need a sign in from the last ten minutes to make a copy and to download it. Every download is in the activity list. An administrator can do both. Another role needs **Export lists** and **Sign in, keys, updates**, each at every club.

## Export a list

To take out some rows for a spreadsheet, open the list, such as **Members**. Set the filters and choose the columns. Then open **More** and choose **Export these rows**.

Harbor says how many rows the file will hold, and writes it while you go on. The clock at the top shows how far it is, and opens **Running work**, where you get the file. Only you can open it, and it is deleted within about a day.

For a list that names people, such as members, invoices, payments or check-ins, Harbor asks you to sign in once more when your last sign in is over ten minutes ago. It asks when you export and when you get the file, so nobody takes it from a screen that was left open.

The file holds only the clubs where your role lets you export. Harbor says how many clubs it left out.

## Export from a terminal

```sh
harbor export ./my-club
```

It writes into a new or empty folder, so it never overwrites anything.

## Export with the API

A key with the permission `export.read` can do the same. It needs a last day, at most one year away. Start an export, read it until its `state` is `done`, then fetch the file.

```sh
curl -X POST -H "X-Api-Key: $HARBOR_KEY" https://harbor.example.com/v1/exports
curl -H "X-Api-Key: $HARBOR_KEY" https://harbor.example.com/v1/exports/$ID
curl -L -H "X-Api-Key: $HARBOR_KEY" https://harbor.example.com/v1/exports/$ID/file -o harbor.zip
```

Such a key can read everything about every member, so give it to one program only, with an end date. The list of keys shows when a copy was last taken with it, and the activity list has every start and every download.

## What an export contains

A small `harbor.json` and one CSV file for each kind of record, in the [import format](import-format-v1.md). Ids are Harbor's own, so everything still points at everything else.

A test in the repository loads a club, exports it, loads the export into an empty install and exports again. It fails if the two exports differ.

The export holds the club's records. It does not hold the audit log, staff accounts or API keys. For a copy of the database itself, see [backups](backups.md).
