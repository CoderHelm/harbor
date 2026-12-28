---
description: Let Harbor follow your current system until the switch, so that the copy stays up to date.
who: Whoever can schedule an export, often the person who looks after your computers
needs: Files that have been matched once
also: sync synchronise automatic daily delivery feed one way update api
---

# 6. Keep current

Set up regular updates, so that each new export comes in by itself and Harbor loads what changed. They go one way: Harbor reads, and writes nothing into your current system.

1. Open your move, choose **Your data**, and press **Set up regular updates**.
2. Choose how often a delivery comes. Once a day is enough. Choose minutes if members look at your classes in Harbor.
3. Choose how many days may lie between two complete ones, and press **Save**.
4. Send the files in one of the ways below.
5. After three deliveries, open **Your data** and read what each changed.

![Regular updates: how they come, and what each delivery changed](../images/move-files-light.webp)

## Ways to send the files

| Way | Hosted | Own install | How |
| --- | --- | --- | --- |
| By hand | Yes | Yes | Press **Send files now** |
| By a program | Yes | Yes | [A key and a few requests](by-a-program.md) |
| Nobody sends any | Yes | Yes | [Connect the system itself](your-app.md) with a key it gives out, and Harbor reads it |
| Nobody sends any | Yes | Yes | [Connect the database](connect.md) of your current system, and Harbor reads it by itself |
| By a command, where the `harbor` program reaches your database | No | Yes | `harbor import deliver <folder> --source old-system` |
| Into the storage of your install | No | Yes | Put the files in `incoming/old-system/<a new folder>/`, and `ready.json` last, with `{}` in it |

If your system can export only what changed, send that often and everything about once a week. Mark such a delivery with `"whole": false` in the request or in `ready.json`, or with `--changes` in the command. Only a complete one can show that a person was deleted.

If your system says when its data was last refreshed, give that time as `taken_at`, with `"refreshed": true`.

A delivery never deletes a person. A member who is missing from a complete export is marked as missing, and stays. A free period, a price for a time or a freeze that your current system took back stops counting here too.

## Deliveries that wait for review

Harbor holds a delivery that looks unusual, loads nothing of it and says why under **Your data**. Open it, and load it or leave it.

| What it says | What to do |
| --- | --- |
| A newer or equal one is in Harbor already. | Leave it. |
| There are no members in this delivery, or far fewer than before. | Look at the export. If the number is right, load it. |
| The first delivery has to hold everything. | Send a complete one. |
| These files are from another system. | Correct the name in the command or the folder. |
| Nobody has said yet who charges the members at a club. | This is the first time, or the club is new. Compare the numbers with your current system, then load it yourself. |
| This changes what members pay at a club where Harbor charges. | Compare it with your current system, then load it yourself. |

The first import of a new club is always loaded by a person.

## Troubleshooting

| What happens | What to do |
| --- | --- |
| Nothing arrives in storage. | Look whether `ready.json` is there. Harbor waits for it, so that it never reads a folder that is still being written. |
| Every delivery changes every member. | A column holds the time of the export. Leave that column out. |
| Harbor refuses a change that staff make. | While your current system runs the club, make the change there. |

## Next steps

[Prove the billing](07-billing.md)
