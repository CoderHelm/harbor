# Connect the app you use today

**Goal:** you paste a key, and Harbor reads your members and what they pay from your current app over the web.

**You need:** the permission to run imports, and somebody who can make a key in the app.

> **Honest first.** No connector has been tried against a real account yet. The list says so beside each app. Do a trial, and compare the numbers with what the app shows itself.

## Steps

1. Open the move, then **Files**, and press **Pick your app**.
2. Search for the app. The list says what comes from it. The page of the app says what does **not** come, and why.
3. Follow the steps there to make a key. A key that can only read is enough.
4. Type in what Harbor asks for, paste the key and press **Connect**.
5. Harbor reads everything once and loads nothing. Under **What we found** you see how many rows there are, and how many the import would refuse, with the first reasons.
6. When the numbers fit, press **Start reading**. From then on Harbor reads what changed by itself, until you switch.

## What is refused, and why

Harbor bills from the day after the last one already billed. If the app does not say that day for a running membership, Harbor refuses the membership and does not guess. It is the same for a price or a payer that is not clear. Correct those with a file of your own.

## Where the key is

- It is sealed before it is stored, and only the part of Harbor that reads can open it. Nobody sees it again, in no page and in no log.
- It goes only to the address of that app. Change what you typed beside it, and Harbor asks for the key again.
- Harbor forgets it when you press **Remove the connection**, and by itself 30 days after the updates were stopped.

## My app is not here

Any app that can export its members works. [Send its files](01-collect.md) and say once which column is which. If you may read its database, [connect that](connect.md).

Take columns with bank account or routing numbers out first. Harbor never keeps those. When a file has one, Harbor throws the files away and says which column it was.

## When it does not work

| Harbor says | Do this |
| --- | --- |
| **The app did not accept the key** | Make a new key and type it in again. Harbor does not keep one that was refused |
| **The key has no right to read …** | Give the key that right in the app |
| **The app asked Harbor to slow down** | Nothing. Harbor tries again at the next read |
| **The data changed again and again** | Read at a quieter time |
| **… does not know what that means** | The app used a word the connector does not have. Send files until it is added |
