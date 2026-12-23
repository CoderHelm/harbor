---
description: Let Harbor follow your current system until the switch, so that the copy is never old.
who: Whoever can schedule an export, often the person who looks after your computers
needs: Files that have been matched once
also: sync synchronise automatic daily delivery feed one way update api
---

# 6. Keep current

At the end a new export comes in by itself, and Harbor loads what changed. It goes one way: Harbor reads, and writes nothing into your current system.

1. Open your move, choose **Files**, and press **Set up regular updates**.
2. Choose how often a delivery comes. Once a day is enough. Choose minutes if members look at your classes in Harbor.
3. Choose how many days may lie between two complete ones, and press **Save**.
4. Send the files in one of the ways below.
5. After three deliveries, open **Files** and read what each changed.

![Regular updates: how they come, and what each delivery changed](../images/move-files-light.webp)

## Ways to send the files

| Way | How |
| --- | --- |
| By hand | Press **Send files now** |
| Nobody sends any | [Connect the database](connect.md) of your current system, and Harbor reads it by itself |
| By a command, from a computer that runs scheduled tasks | `harbor import deliver <folder> --source old-system` |
| Into the storage of your own install | Put the files in `incoming/old-system/<a new folder>/`, and `ready.json` last, with `{}` in it |
| By a program | The [routes for moving data](../api.md) do the same as the page |

If your system can export only what changed, send that often and everything about once a week. Mark such a delivery with `--changes`, or with `{"whole": false}` in `ready.json`. Only a complete one can show that somebody was deleted.

If your system says when its data was last refreshed, give that time as `taken_at` in `ready.json`, with `"refreshed": true`.

A delivery never erases anybody. A member who is missing from a complete export is marked as missing, and stays.

## When a delivery waits for you

Harbor holds a delivery that looks odd, loads nothing of it and says why under **Files**. Open it, and load it or leave it.

| What it says | What to do |
| --- | --- |
| A newer or equal one is in Harbor already. | Leave it. |
| There are no members in this delivery, or far fewer than before. | Look at the export. If the number is right, load it. |
| The first delivery has to hold everything. | Send a complete one. |
| These files are from another system. | Correct the name in the command or the folder. |

## What can go wrong

| What happens | What to do |
| --- | --- |
| Nothing arrives. | Look whether `ready.json` is there. Harbor waits for it, so that it never reads a folder that is still being written. |
| Every delivery changes everybody. | A column holds the time of the export. Leave that column out. |
| Harbor refuses a change that staff make. | While your current system runs the club, make the change there. |

## Next

[Prove the billing](07-billing.md)
