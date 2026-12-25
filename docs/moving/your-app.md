# Connect the app you use today

You tell Harbor which app your club uses now and give it a key. Harbor then copies your members and what they pay out of that app by itself. Your current app stays as it is, and you keep working in it until the day you switch.

A **key** is a long password that your app makes for another program. With it Harbor can look things up there. You do not give Harbor your own password.

Harbor first only looks and counts, so that you can compare before anything is loaded.

## What you need

- **From your current app:** somebody who may change its settings, because only they can make a key. Some apps give keys only on certain plans. Harbor tells you where to click in the app once you pick it.
- **In Harbor:** the permission to bring data in. Ask an administrator if you do not see **Move data**.
- **A number to compare with:** how many members your current app says you have. Write it down before you start.

## What you click

1. Open **Move data** and your club under **Clubs that are moving**. If it is not there, press **Start a move** and give your current app a short name, such as `old-app`.
2. Press **Files**, then **Pick your app**, and search for the name of your app.
3. Open it. The page says what Harbor can bring from it, what it cannot, and how to make the key, step by step.
4. Make the key in your current app and copy it. If you can choose, make one that can only read.
5. Back in Harbor, fill in the form, paste the key and press **Connect**. Harbor may ask you to sign in again first.
6. Wait for **What we found**. It shows how many members and memberships are there. **Nothing is loaded yet.** Compare with the number you wrote down.
7. When the numbers fit, press **Start reading**. Now Harbor loads them, and keeps the copy up to date until you switch.

If a number does not fit, stop there and ask. Nothing has happened in Harbor or in your current app.

## Work in Harbor before you switch

Some apps can work together with Harbor. The list of apps says **Works together with Harbor** beside them. Your staff then book, scan and change members in Harbor, and Harbor does the same in your current app at once.

1. Open your club under **Move data**, then **Connection**, and press **Change** beside **Connected data**.
2. Choose what Harbor sends to your current app, such as classes or entry.
3. Type the ID that your current app uses for each desk and door. You find it in the settings of that app.
4. Press **Save**, and scan one card at each door.

The page lists each door that has no ID. At such a door Harbor asks your current app about the person and names no door. If there is no answer, the copy in Harbor or the front desk decides, as you chose.

Under **Visits not sent** you see how many visits your current app may not have, and why.

## How long it takes

Filling in the form takes a few minutes, once you have the key.

How long Harbor reads depends on your app, because every app limits how fast it can be asked. A small club can be done in minutes. An app that only gives one member at a time can take many hours for a large club, and the page of that app says so.

You do not have to wait in front of it. Close the page and come back later.

Harbor reads everything twice: once to count, and once when you press **Start reading**. After that it asks for what changed, and once a day for everything.

## What happens if you stop halfway

| You | What happens |
| --- | --- |
| Close the page before you press **Connect** | Nothing was saved. Start again |
| Close the page while Harbor reads | Harbor goes on. You find the result under **Files** |
| Stop after **What we found** | Nothing is loaded. The key stays until you press **Remove the connection** |
| Press **More**, then **Stop reading** later | Harbor stops asking your app. The part it is reading right now may still arrive. What was loaded stays. Press **Start reading** to go on |
| Press **Remove the connection** (under **More** once Harbor reads by itself) | Harbor forgets the key. What was loaded stays. You can also delete the key in your current app |

None of this changes anything in your current app.

## Some rows are refused

Harbor would rather leave a membership out than charge somebody wrongly. It refuses one when your app does not say clearly:

- until which day the member has already paid,
- how much comes next,
- or who pays.

**What we found** shows how many, with the first reasons. After loading, the refused rows are in two places:

- **A membership that somebody pays for** is under **Switch**, one by one, with the name and the price. Your club cannot switch until each one is corrected, or somebody has said why nobody pays for it. So none is forgotten.
- **Everything else** is under **Files**.

Correct the member in your current app if you can, and Harbor picks it up at the next read. Or send the missing answers in a spreadsheet.

## My app is not in the list

That is fine. Any app that can export its members works: [send its files](01-collect.md) and say once which column is which.

Before you send a file, delete columns with bank account or routing numbers. Harbor never keeps those. If a file has one, Harbor throws the files away, says which column it was, and you send them again without it.

If somebody can let Harbor into the database of your app, you can [connect that](connect.md).

## When Harbor says something is wrong

| Harbor says | Do this |
| --- | --- |
| **The app did not accept the key** | Copy the key again, all of it. If that does not help, make a new one. Harbor does not keep a key that was refused |
| **The key has no right to read …** | In your current app, let the key read that part |
| **The app asked Harbor to slow down** | Nothing. Harbor tries again by itself if it already follows the app. Otherwise press **Look again** later |
| **The data changed again and again** | Press **Look again** at a quieter time, such as the evening |
| **… does not know what that means** | Your app uses a word Harbor has not learned. Send files instead, and tell whoever looks after your Harbor |
| **Harbor does not have the key** | Press **Change** and type the key again |

## Where the key is

Harbor locks the key away as soon as you send it. Nobody can see it again, on no page and in no log, and it is only ever sent to that app. If you change the other things in the form, Harbor asks for the key again. If the updates are stopped, Harbor forgets the key by itself after 30 days.
