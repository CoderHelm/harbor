---
menu: How migration works
description: The eleven steps from your first export to the day your old system can go, and who runs what on the way.
who: A person who leads the move, with finance and the front desk
also: migrate migration change system cutover plan steps transfer overview
---

# Moving a club to Harbor

A club moves to Harbor in eleven steps. Your current system stays in charge until the tenth, so you can check, prove and rehearse everything first. You can go back until you close the move.

Harbor charges nobody before you have confirmed that your current system has stopped, and an export made after that agrees. From then on no file can make days billable again that were billed before.

## The eleven steps

| | Step | What you do | It is done when |
| --- | --- | --- | --- |
| 1 | [Collect](01-collect.md) | Ask your providers for your data | Everything you need is here |
| 2 | [Match](02-match.md) | Tell Harbor what each column is, once | No column or word is left open |
| 3 | [Check](03-check.md) | Correct what was refused | Every refused row has a reason |
| 4 | [Trial load](04-trial.md) | Load a copy | Rows and money agree on both sides |
| 5 | [Compare](05-look.md) | Compare members you know | Everyone picked is right |
| 6 | [Keep current](06-current.md) | Let the copy follow your current system | Three deliveries in a row came in well |
| 7 | [Prove billing](07-billing.md) | Compare two months of bills | Both match, or are explained |
| 8 | [Prices for new members](08-prices.md) | Publish what each plan costs from now on | Every plan you sell has a price |
| 9 | [Rehearse](09-rehearse.md) | Do the whole switch, and go back | It went there and back |
| 10 | [Switch](10-switch.md) | Press once, before you open | Harbor runs the club |
| 11 | [Close](11-close.md) | Watch the first week and the first bills | The first month has closed |

## Start a move

1. Open **Settings**, then **Move data**, and press **Start a move**.
2. Write the club as your current system calls it, the day of the switch and the day of the month it bills. You can change them later.
3. Press **Start**.

The club now has a page of its own. Harbor looks at its data to say which steps are done, what is next and what is in the way.

A step that says **Needs you** has a fault that somebody has to deal with, such as a membership nobody would bill. It comes before every other step. A newer file can bring one back to a step that was done.

![The page of a move: the next step on top, and the eleven steps below, each with what Harbor saw](../images/move-steps-light.webp)

## Which system runs what

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme: dark)" srcset="../images/drawings/switch-phone-dark.svg">
  <source media="(max-width: 640px)" srcset="../images/drawings/switch-phone-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="../images/drawings/switch-wide-dark.svg">
  <img alt="Seven weeks, with the switch at the end of the fourth. Members and desk: your current system until the switch, then Harbor. Charging: your current system until the switch, then nobody until you confirm, then Harbor. Classes, if taken over first: Harbor from the third week. Class pages and photographs: Harbor from the first day." src="../images/drawings/switch-wide-light.svg">
</picture>

| | Until the switch | After it |
| --- | --- | --- |
| Members, memberships, notes | Your current system | Harbor |
| Charging | Your current system | Nobody, until your current system has stopped and a new export agrees. Then Harbor |
| Classes and bookings | Your current system, unless you [take the classes over first](classes.md) | Harbor |
| Names, descriptions and photographs of classes | Harbor | Harbor |

What your current system runs is read only in Harbor. The page says **Run by your current system** and when the data is from.

## How totals are checked

After each load Harbor counts. The rows in your files must equal the rows loaded and the rows refused, and the money must be the same for each club. If it is not, Harbor says where.

## Return to your old system

You can [go back](going-back.md) until you close the move. Harbor lists what changed since the switch, so that your old system can be brought up to date.

## Hosted and self-hosted

The eleven steps are the same. When Harbor runs [on our servers](../hosted.md), files come in through the page or [through the API](by-a-program.md). An install in your own account can also take them from a command or from its storage.

## Move several clubs

Each club is a move of its own, with its own dates. A club that is not ready does not hold up the others. Begin with a small one, where the staff want to change.

## Try a move with invented files

Press **Try it with invented files** under **Move data**. You get the exports of a club that does not exist, with the kinds of mistakes real ones have. [What is in them](../../examples/moving/README.md) says what to find. Use a [Harbor on your own computer](../try-it.md) for this, and not the one your club will run on.

## Next steps

- [Timeline of a move](how-long-it-takes.md)
- [What to ask for](what-to-ask-for.md), with a letter you can send today
- [Connect the app you use today](your-app.md), if it gives out a key. Harbor reads it over the web
- [Connect your current system](connect.md), if you may read its database. Nobody has to make files then
