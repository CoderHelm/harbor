# Moving a club to Harbor

You run your club on another system today and want to run it on Harbor. This guide takes you there, one step at a time, with nobody charged twice, nobody forgotten, and a way back.

You do not need to be technical. You need someone who knows your present reports, someone from finance, and a front desk that is willing to look closely.

> **Honest first.** Harbor is new, and no real club has moved with it yet. Move one small club first, and check more than this guide asks for. Where something is not built yet, the page says so.

## The whole move on one page

| | Step | What happens | It is done when |
| --- | --- | --- | --- |
| 1 | [Collect](01-collect.md) | You ask your providers for your data | Everything you need is here |
| 2 | [Match](02-match.md) | You tell Harbor what each column is, once | No column or word is left open |
| 3 | [Check](03-check.md) | You correct what was refused | No refused row is without a reason |
| 4 | [Trial load](04-trial.md) | Harbor loads a copy. Nobody is billed | Rows and money agree on both sides |
| 5 | [Look](05-look.md) | Staff compare members they know | Everyone picked is right |
| 6 | [Keep current](06-current.md) | Harbor follows your current system, every day | Three deliveries in a row came in well |
| 7 | [Prove billing](07-billing.md) | Harbor works out a month you have billed already | Two months match, or are explained |
| 8 | [Prices for new members](08-prices.md) | You publish what each plan costs from now on | Every plan you sell has a price |
| 9 | [Rehearse](09-rehearse.md) | You do the whole switch and go back | It went there and back |
| 10 | [Switch](10-switch.md) | One press, before you open | Harbor runs the club |
| 11 | [Close](11-close.md) | You watch the first week and the first bills | The first month has closed |

In Harbor, open **Move data** and press **Start a move**. Every club gets its own page with these eleven steps. Harbor looks at its own data to say which are done, and tells you what is in the way of the next one.

![The page of a move: eleven steps, what is next and what is in the way](images/steps.png)

## Who runs what, and when

Your current system stays in charge until the day of the switch. Harbor follows and changes nothing on its own. This is the rule that keeps a member from being charged twice.

```mermaid
gantt
    dateFormat YYYY-MM-DD
    axisFormat Week %W
    section Members and desk
    Your current system       :a1, 2030-01-07, 28d
    Harbor                    :active, a2, after a1, 21d
    section Charging
    Your current system       :b1, 2030-01-07, 28d
    Nobody, until you confirm :crit, b2, after b1, 1d
    Harbor                    :active, b3, after b2, 20d
    section Classes
    Your current system       :c1, 2030-01-07, 14d
    Harbor                    :active, c2, after c1, 35d
    section Class pages and photographs
    Harbor                    :active, d1, 2030-01-07, 49d
```

The same in words:

| | Before | From the switch on |
| --- | --- | --- |
| Members, memberships, notes | Your current system. Harbor shows them read only, with the time they were last brought up to date | Harbor |
| Charging | Your current system | Nobody, until you confirm that your current system has stopped. Then Harbor |
| Classes and bookings | Your current system, or Harbor if you [take the classes over first](classes.md) | Harbor |
| Names, descriptions and photographs of classes | Harbor, from the first day | Harbor |

Every page in Harbor that shows followed data says **Run by your current system**. If somebody tries to change it there, Harbor says where to make the change. The database refuses it too, so no other program can do it by accident.

## How long it takes

These are our suggestions, not promises. Harbor works out real dates from the day you choose and your billing day.

**A small club**, one location and a few hundred members: about two weeks to the switch.

| Days before | |
| --- | --- |
| 14 to 11 | Ask, match, check |
| 9 | Trial load |
| 8 to 6 | The desk looks at members |
| 7 to 3 | Prove the last two months of billing |
| 4 to 3 | Set the prices for new members |
| 2 | Rehearse |
| 0 | Switch |
| The 5 weeks after | Daily checks, the first bills, close |

**A large club**, several locations and thousands of members: three to four months.

| Weeks before | |
| --- | --- |
| 16 to 13 | Ask. The payment provider often needs the longest |
| 14 to 11 | Match and check |
| 11 to 10 | Trial load |
| 10 to 7 | The desk looks, club by club |
| 10 to 0 | Harbor follows every day |
| 9 to 1 | Prove two billing months as they happen |
| 3 to 1 | Set the prices for new members |
| The last 10 days | Rehearse |
| 0 | Switch the first club. The others follow on their own dates |

**The best day to switch** is a quiet weekday, three to seven days after a billing day. Then a month has just been billed, and there are weeks before the next one.

## Several clubs

Each club is a move of its own, with its own dates. One that is not ready holds up no other. Start with the club whose staff want it most, and not with the largest.

## Try it before you have your own files

Press **Try it with invented files** under **Move data**. You get the exports of a club that does not exist, with the kinds of mistakes real ones have. The pictures in this guide were made with [them](../../examples/moving/README.md).

Use a Harbor of its own to practise in, and not the one your club will run on.

## More pages

- [What to ask for](what-to-ask-for.md), with a letter to send today
- [Connect your current system](connect.md): when you may read its database, nobody has to make files
- [Matching columns](matching.md): dates, status words and money, and what usually goes wrong
- [Proving the billing](billing-proof.md), for finance
- [Moving payments](payments.md): cards, bank accounts, and what to do when they cannot move
- [Moving a few people first](some-people-first.md)
- [Taking over the classes](classes.md)
- [The run sheet](run-sheet.md), to print
- [Going back](going-back.md)
- [Questions people ask](questions.md)
