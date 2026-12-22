# Taking your data out

Harbor writes your clubs, people, families, plans, memberships, balances and notes into the same plain files it reads. There is no form to fill in and nobody to ask.

## From the back office

Open **Move data** and choose **Make a copy**. When it is written, download the zip. Harbor keeps it for a day and then deletes it.

![The panel for taking data out, with the number of rows, the size and a download button](../site/static/shots/copy-wide-light.webp)

## From a terminal

```sh
harbor export ./my-club
```

It writes into a new or empty folder, so it never overwrites anything.

## From a program

A key with the permission `export.read` can do the same. Start an export, read it until its `state` is `done`, then fetch the file.

```sh
curl -X POST -H "X-Api-Key: $HARBOR_KEY" https://harbor.example.com/v1/exports
curl -H "X-Api-Key: $HARBOR_KEY" https://harbor.example.com/v1/exports/$ID
curl -L -H "X-Api-Key: $HARBOR_KEY" https://harbor.example.com/v1/exports/$ID/file -o harbor.zip
```

## What you get

A small `harbor.json` and one CSV file for each kind of record, in the [import format](import-format-v1.md). Ids are Harbor's own, so everything still points at everything else.

A test in the repository loads a club, exports it, loads the export into an empty install and exports again. It fails if the two exports differ.

The export holds the club's records. It does not hold the audit log, staff accounts or API keys. For a copy of the database itself, see [backups](backups.md).
