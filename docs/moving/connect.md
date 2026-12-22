# Connect your current system

**Goal:** nobody makes files. Harbor reads your current system's database by itself, every few minutes if you like, until the day you switch.

**Who:** whoever looks after your computers, for about an hour. After that it runs alone.

**You need:** permission to read the database, or a copy of it that is kept for reports. [What to ask for](what-to-ask-for.md#the-best-answer-let-us-read-it) has a letter for that. If the answer is no, [files](06-current.md) work just as well. They are only more work.

> **Honest first.** This is new and has not been proven with any database yet, not with PostgreSQL and not with MySQL or MariaDB. Databases that only speak the PostgreSQL language, such as older ones made for large reports, may need changes. Try yours with `--write` first, and tell us what it said.

## How it goes

```mermaid
flowchart LR
  db[(Your current system)] -- reads only --> bring[harbor bring, on a computer that is let in]
  bring -- files, with a key --> harbor[Harbor]
  harbor --> check[The same checks as for any file] --> data[(Members, memberships, balances, classes)]
```

One command runs on a computer that your current system lets in: a computer in the office, or a small server. It reads, writes the files on that computer, sends them to Harbor and removes them. It never changes anything in your current system.

## 1. Get a recipe

A recipe says which table holds what. It is one text file. If somebody else with the same system wrote one, use theirs. If not, Harbor can look at the tables and write a first one for you to correct: `harbor recipe`. [How to write a recipe](../recipe.md) explains every line.

A recipe holds no password and no member, so you can share yours.

## 2. Look before you send anything

Install [the harbor program](../install.md) on that computer, then:

```
harbor bring --recipe harbour-desk.toml --write first-look
```

It asks for the address, the name of the database, the user and the password. The password is not shown while you type. Then it reads everything into a new folder called `first-look`, and says how many rows each file has.

Compare the numbers with what your current system says. Look for ten members you know. `harbor import check first-look` lists everything Harbor would refuse, and why.

The folder holds your members' data. Delete it when you are done.

## 3. Tell Harbor to follow

In Harbor, open the move, then **Files**, and press **Set up regular updates**. Use the name that is in the recipe after `source`. Then press **Set up the reader** and make a key. It is shown once, with the commands to use it. It can hand over files for this system and do nothing else.

## 4. Bring it

```
export HARBOR_URL=https://harbor.tidewater.example
export HARBOR_KEY=hbr_...
harbor bring --recipe harbour-desk.toml
```

The last line says how it went: **Done** with the number of rows and how old they are, or **Failed** with the reason. The first time brings everything. After that it brings only what changed, and everything again as often as you chose.

## 5. Keep it current

Either leave the command running:

```
harbor bring --recipe harbour-desk.toml --every 15m
```

or let the scheduler of the computer start it without `--every`. It ends with 0 when it went well and with 1 when it did not. Two never run at the same time, so a slow one does no harm.

Nobody can type a password at night. Give it to the command this way:

| | |
| --- | --- |
| `HARBOR_SOURCE_HOST`, `HARBOR_SOURCE_PORT` | Where the database is |
| `HARBOR_SOURCE_DATABASE`, `HARBOR_SOURCE_USER` | Its name, and who reads |
| `HARBOR_SOURCE_PASSWORD_FILE` | A file with the password that only this user of the computer can open. `HARBOR_SOURCE_PASSWORD` works too |
| `HARBOR_SOURCE_CERTIFICATES` | Your provider's own certificates, if they sent you a file |
| `HARBOR_RECIPE`, `HARBOR_URL`, `HARBOR_KEY` | The recipe, Harbor, and the key |

If the computer is off, nothing is lost and nothing is wrong. The data in Harbor gets old, Harbor says so on every page, and the next run brings what was missed.

## Before you go on

- The numbers agree with your current system.
- Three runs in a row ended with **Done**.
- You turned the computer off for a while, and Harbor warned you.

## What goes wrong

| It says | Do this |
| --- | --- |
| **There is no server called …** | A typing mistake in the address |
| **… did not answer** | They do not let you in yet. Send them the address you connect from |
| **… refused the connection** | The port is wrong, or the database is not open to the outside |
| **The name or the password is wrong** | Copy both again. Some databases say this too when they do not know your address |
| **The certificate … could not be trusted** | It says why. Often you need the file with your provider's certificates, or the address has to be written exactly as they gave it. Harbor has no way to skip this check, because the password would go to whoever answers |
| **The reader has no right to read this** | Ask them to let the user read that table. It is named |
| **A table or a column … is not there any more** | They changed their tables. Correct the recipe. Until then nothing is loaded, and nothing in Harbor changes |
| **The data there is from …** | Their copy is not being refreshed. Harbor would rather have none than old data. Ask them |
| **The check in the recipe says …** | Part of the data was missing at that moment. Try again. If it stays, ask them |
| **Harbor did not load this and changed nothing** | A delivery looks odd. [Look at it](06-current.md#a-delivery-that-looks-odd-waits-for-you) and decide |

When you have switched, delete the key and ask your provider to remove the reader.
