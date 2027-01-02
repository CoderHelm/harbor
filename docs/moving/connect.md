---
menu: Connect the database
description: Let Harbor read the database of your current system by itself, so that nobody makes files.
order: 25
who: Whoever looks after your computers, for the first time
needs: Permission to read the database, or a copy of it that is kept for reports
also: database connection postgres mysql mariadb sql recipe reader sync password certificate
---

# Connect your current system

Let Harbor read the database of your current system by itself, as often as every few minutes, until the day you switch. It only reads, and nobody makes files any more.

[Ask for permission](what-to-ask-for.md#the-best-answer-let-us-read-it) with the letter there. If the answer is no, [files](06-current.md) work as well. They are only more work.

## Two ways

| | Harbor reads by itself | A computer of yours reads |
| --- | --- | --- |
| **For whom** | Most clubs | A provider who only lets in a computer you have, or a database so large that one read takes more than 14 minutes |
| **You do** | Type in the connection once | Install a program and keep it running |
| **Costs** | Nothing much. More if your provider only lets in known addresses, because [AWS charges for the address by the hour](../costs.md#only-while-you-read-another-system) | Nothing |

Both use the same recipe and only read. What they bring goes through the same checks as any file.

## Harbor reads by itself

1. Open the move, then **Your data**, and press **Connect the database**.
2. If your provider only lets in known addresses, press **Get an address** first and send them the one that appears. More on [what it costs](#an-address-of-your-own) below.
3. Type in the server, the port, the name, the user and the password. Paste [a recipe](../recipe.md) if somebody gave you one. Harbor asks you to sign in again, because a password is being saved.
4. Read **What Harbor found**. Harbor tries the connection at once and loads nothing. Without a recipe it looks at the tables and writes a first one, which you read, correct and save. With one it counts every file. Compare the numbers with what your current system says.
5. Press **Start reading**. Harbor brings everything, and it waits under **Your data** until somebody has looked at it and loads it. After that Harbor brings only what changed, and loads it by itself as long as your current system charges at the clubs. **Change the updates** under Files says how often.

### The password

- It is sealed before it leaves the page's server, and only the reader can open it. It is not in Harbor's database, and no page, log or message shows it.
- It goes only to the server it was typed for. Change the server, the user, the database or the certificates, and Harbor asks for it again.
- Saving, changing or removing it takes somebody who may run imports and has just signed in. The activity page says who did it and when.
- If your provider says it is wrong, Harbor stops trying until you correct it, so that the account there is not locked.
- Harbor opens every connection for reading only, and says whether the user you were given could also change data, or that it could not tell. Ask your provider for one who cannot.
- Harbor forgets it when you press **Remove the connection**, and by itself 30 days after the updates were stopped.

### An address of your own

Without one, Harbor calls from a different address each time. Many providers let in only addresses on a list. **Get an address** makes one that stays, in your AWS account. [AWS charges for it by the hour](../costs.md#only-while-you-read-another-system) until it is released. It can take half an hour to appear.

Press **Release address** when you have switched. If you forget, Harbor releases it two weeks after nothing uses it. Another one later has another number, so tell your provider again.

On a server that many teams share, whoever runs the server decides about the address, and it is the same for every team. Harbor reads there once an hour at most.

## A computer of yours reads

One command runs on a computer that your current system lets in: a computer in the office, or a small server. It reads, writes the files on that computer, sends them to Harbor and removes them.

### 1. Get a recipe

A recipe says which table holds what. It is one text file. If somebody else with the same system wrote one, use theirs. If not, Harbor can look at the tables and write a first one for you to correct: `harbor recipe`. [How to write a recipe](../recipe.md) explains every line.

A recipe holds no password and no member, so you can share yours.

### 2. Look before you send anything

Install [the harbor program](../install.md) on that computer, then:

```
harbor bring --recipe harbour-desk.toml --write first-look
```

It asks for the address, the name of the database, the user and the password. The password is not shown while you type. Then it reads everything into a new folder called `first-look`, and says how many rows each file has.

Compare the numbers with what your current system says. Look for ten members you know. `harbor import check first-look` lists everything Harbor would refuse, and why.

The folder holds your members' data. Delete it when you are done.

### 3. Tell Harbor to follow

In Harbor, open the move, then **Your data**, and press **Set up regular updates**. Use the name that is in the recipe after `source`. Then press **set up the reader** and make a key. It is shown once, with the commands to use it. It can hand over files for this system and do nothing else.

### 4. Bring it

```
export HARBOR_URL=https://harbor.tidewater.example
export HARBOR_KEY=hbr_...
harbor bring --recipe harbour-desk.toml
```

The last line says how it went: **Done** with the number of rows and how old they are, or **Failed** with the reason. The first time brings everything. After that it brings only what changed, and everything again as often as you chose.

The first one ends with **Harbor did not load this and changed nothing. Nobody has said yet who charges the members at** your clubs. That is right: a person looks at the first one. Open it under **Your data**, compare the numbers and load it yourself. The ones after it come in by themselves, as long as your current system charges at the clubs.

### 5. Keep it current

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
- If a computer of yours reads: you turned it off for a while, and Harbor warned you.

## Limitations

- Harbor has read PostgreSQL 16, MariaDB 11.8 and MySQL 8.4 with invented data. A database that only speaks the PostgreSQL language, such as an older one made for large reports, may need changes to the recipe. Try yours with `--write` first.

## Troubleshooting

| What it says | What to do |
| --- | --- |
| **There is no server called …** | A typing mistake in the address |
| **… did not answer** | They do not let you in yet. Send them the address you connect from |
| **… refused the connection** | The port is wrong, or the database is not open to the outside |
| **The name or the password is wrong** | Copy both again. Some databases say this too when they do not know your address |
| **The certificate … could not be trusted** | It says why. Often you need the file with your provider's certificates, or the address has to be written exactly as they gave it. Harbor has no way to skip this check, because the password would go to whoever answers |
| **… is inside a private network** | Harbor in AWS only reaches servers on the internet. Use a computer of yours inside that network |
| **The reader has no right to read this** | Ask them to let the user read that table. It is named |
| **A table or a column … is not there any more** | They changed their tables. Correct the recipe. Until then nothing is loaded, and nothing in Harbor changes |
| **The data there is from …** | Their copy is not being refreshed. Harbor would rather have none than old data. Ask them |
| **The check in the recipe says …** | Part of the data was missing at that moment. Try again. If it stays, ask them |
| **Harbor did not load this and changed nothing** | A delivery looks odd. [Look at it](06-current.md#deliveries-that-wait-for-review) and decide |

When you have switched, remove the connection or the key, and ask your provider to remove the reader.

## Next steps

[Read what each delivery changed](06-current.md)
