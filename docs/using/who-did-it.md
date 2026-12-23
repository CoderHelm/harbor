---
menu: Activity history
description: Find who changed something, when, and why.
order: 40
who: Any role that can see activity, such as Administrator, Club manager or Finance
also: audit log activity history undo mistake cancelled changed who did it question access
---

# Activity history

Ask in your own words, and Harbor answers with the name, the day and the reason. Harbor records every change with who made it, the day and the time. Nobody can change or delete these entries, not even an administrator.

1. Open **Settings**, **Activity**.
2. Type a question and press **Ask**.
3. Read the answer above the list, and the lines it comes from below.

![Activity, asked who gave Omar Dahl access, with the answer above the line it comes from](../images/activity-light.webp)

**For one member:** open the person and choose **History**. It has what was done, by whom and why.

| You ask | You get |
| --- | --- |
| who cancelled Wren Holt's membership | The name and the time, and below it the line with the last day and the reason |
| who gave Priya access | Who gave each role, at which club, and who invited them |
| what did Noor do yesterday | Everything Noor did that day |
| refunds over 100 last week | Each refund, with the amount and who gave it |
| who froze memberships between Dec 1 and Dec 15 | Each freeze, with its dates |
| when did Grace Lin change prices at Tidewater North | The time, and what the prices were before |
| why was Wren Holt's booking cancelled | The reason that was given |
| who published plans last week | Each plan, price or page that went out, with what is different |

You can name a member, somebody on your staff, an API key, a club, a day, a month, an amount, and what was done. Your question stays in Harbor. It is not sent to anybody else.

## Check what was understood

Under the field are the filters your question was turned into: who, to whom, what, club and when. Change any of them and the list follows.

| What it says | What to do |
| --- | --- |
| Not understood, and a word | That word was left out. Say it another way, or choose a filter. |
| Who is “Holt”? | The name fits more than one person. Choose one of the names below it. |

## Read a line

A line is one sentence, such as **Cancelled the All Clubs membership of Wren Holt**. Below it are what changed, what it was before, and the reason if one was asked for. Every time in the list goes by one clock, which is named beside **When**. That is the clock of the club chosen at the top, or your own with **All clubs**. When the club of a line has another clock, its time stands below the sentence.

Many changes made at once are one line. Press **Show all** to see each of them.

| Who it says | What it means |
| --- | --- |
| A name | Somebody on your staff, or the member |
| A name with **API key** | A program with a key. It also says who made the key |
| **Harbor** | It happened by itself, such as a freeze that ends on its day |
| **The payer** | Somebody opened a link you sent them, to pay or to store a card |
| **Harbor support** | You let support in, and they looked. The line says who it was |
| **From your former system** | It was brought in with your data. Nobody here did it |

Lines are also written when somebody looks at what is sensitive, such as an export or a file of members, and when somebody tries what they are not allowed to do.

## Follow a payment

A payment has a line for each thing that became of it, whoever did it: asked for, paid, declined, given back, disputed, or marked for somebody to look at. The billing of a month says who started it, who paused it and who went on. When Harbor paused it by itself, the line says why.

Harbor also leaves a line when it holds something back: a bill it does not charge yet, or a payment without an answer that it looks for and does not ask for a second time. Each has the amount and the reason.

A member who falls behind has a line for each step: put on the list of who owes, a promise that was not kept, blocked, and the block lifted again.

## When a club moves to Harbor

Each decision has its line, with the reason that was given:

- who chose the members who come first
- who let the club switch without a check
- who switched it
- who confirmed that the former system stopped billing
- who gave it back

Ask **who switched Tidewater North**, or choose **Switching to Harbor** where it says **Anything done**. Members who were chosen have it in their own history too.

## Look where you are

The same lines are on the page of what they are about.

- **A member** has them under **History**, with what is planned.
- **A membership** that has ended or is frozen says at the top who did it.
- **A user** under **Settings** shows who gave each role and when, what changed about their access, and what they did.
- **A role, an API key and a class** each have their own history.
- **A plan, a price, a page and whatever else you publish** have them under **History**, below the versions: who wrote, approved and published.

## Who may see it

If you do not see **Activity**, your role does not include it. [Roles and permissions](../staff/roles.md) says who can give it to you.

You still see the history of the members and memberships you can open, without what is about health, documents or the access of other staff. A role for one club shows the lines of that club.

When a person has to be erased by law, the line stays and their name is gone.

## Take it with you

**Download these lines** gives you the lines the filters show, for a spreadsheet. A program gets the same from the [API](../api.md) at `GET /v1/audit-log`, and hears of each change of access from [an event](../events.md).
