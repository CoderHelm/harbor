# 6. Keep current

**Goal:** Harbor follows your current system by itself, so that the copy is never old.

**Who:** whoever can schedule an export. That is often the provider or whoever looks after your computers.

**How long:** a morning to set up. Then it runs until the switch.

## Before you start

- The files have been [matched](02-match.md) once.
- You know how often your current system can export. Once a day is enough. Every few minutes is better when you want to show classes to members.

## Do this

1. Open the move, then **Files**, and press **Set up regular updates**.
2. Say how often a delivery comes, and how often one of them holds everything.
3. Choose how the files get here:

| | For whom | How |
| --- | --- | --- |
| **By hand** | A small club for two weeks | Drop the files under **Move data**, as before |
| **From the app itself** | A club whose app is in the list and gives out keys | [Connect the app you use today](your-app.md) |
| **From its database** | A club whose provider lets it read the database | [Connect your current system](connect.md). Harbor reads it, and nobody makes files any more |
| **By a command** | Someone with a computer that runs scheduled tasks | `harbor import deliver <folder> --source <name>` |
| **Into the club's own storage** | Whoever runs the installation | Put the files in `incoming/<name>/<any new folder>/`, and `ready.json` last. An empty `{}` in it is enough |
| **By the API** | A developer | [Imports](../import-format-v1.md) have the same steps as the page |

4. Wait for three deliveries. Then look at the list of runs.

![Regular updates, with what each delivery changed](images/files.png)

**Whole deliveries and changes.** Most systems can only export everything, and that is fine: Harbor finds what changed. If yours can export only what changed, send that often, and everything about once a week. Mark a delivery of changes with `--changes`, or `{"whole": false}` in `ready.json`. If your system says itself when its data was last refreshed, give that time as `taken_at` with `"refreshed": true`. Only a whole one can show that somebody was deleted.

**A delivery never erases anybody.** A member who is missing from a whole export is marked as missing, and stays until somebody decides. A free period, a price for a time or a freeze that your present system took back stops counting here too.

## A delivery that looks odd waits for you

Harbor holds it, changes nothing and tells you, when

- it is older than what is here already
- a file is missing, or much smaller than the time before. You choose how much
- it has a heading or a status word that nobody has seen before
- it comes from another system than it says

Open it, see why, and load it or leave it. When no delivery comes in twice the expected time, Harbor warns you, and every page goes on showing how old the data is.

## How to check

The step is done when the last three deliveries came in on time, whole, and with nothing refused that nobody explained.

## What goes wrong

| | |
| --- | --- |
| **Nothing arrives** | Look whether `ready.json` is there. Harbor waits for it, so that it never reads a folder that is still being written |
| **Every delivery changes everybody** | A column holds the time of the export. Leave that column out |
| **A change made in Harbor is gone** | While your current system runs the club, changes belong there. Harbor refuses them and says so |
| **Two deliveries arrive in the wrong order** | The older one is held. Leave it |

Next: [Prove billing](07-billing.md)
