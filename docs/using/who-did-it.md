---
title: Who did it?
menu: Who did it?
description: Asking who cancelled a membership, who gave somebody access, or what somebody did yesterday.
order: 9
---

# Who did it?

Harbor writes down every change with the name of whoever made it, the time, and what it was before. You can ask for it in your own words.

## Ask a question

Open **Settings**, then **Activity**. Type a question and press Enter.

| You ask | You get |
| --- | --- |
| who cancelled Wren Holt's membership | The name and the time, and below it the line with the last day and the reason |
| who gave Priya access | Who gave each role, at which club, and who invited them |
| what did Noor do yesterday | Everything Noor did that day |
| refunds over 100 last week | Each refund, with the amount and who gave it |
| who froze memberships between Dec 1 and Dec 15 | Each freeze, with its dates |
| when did Grace Lin change prices at Tidewater North | The time, and what the prices were before |
| why was Wren Holt's booking cancelled | The reason that was given |

You can name a member, someone on your staff, an API key, a club, a day, a month, an amount, and what was done.

Harbor does not send your question anywhere. It looks for names, days, amounts and the words for what people do.

## Check what was understood

Under the field are the filters your question was turned into: who, to whom, what, club and when. Change any of them and the list follows.

- **A word it does not know** is named, so you can see it was left out.
- **A name that fits more than one person** gives you the choice. Nothing is answered until you pick one.

## Read a line

A line is one sentence, such as **Cancelled the All Clubs membership of Wren Holt**. Below it are what changed, what it was before, and the reason if one was asked for. Times are those of the club.

Many changes made at once are one line. Open it to see each of them.

| Who it says | What it means |
| --- | --- |
| A name | Somebody on your staff |
| A name with **API key** | A program with a key. It also says who made the key |
| **Harbor** | Something that happens by itself, such as a freeze that ends on its day |
| **From your former system** | It was brought in with your data. Nobody here did it |

## When a club moves to Harbor

Each decision has its line, with the reason that was given: who chose the members who come first, who let the club switch without a check, who switched it, who confirmed that the former system stopped billing, and who gave it back. Ask **who switched Tidewater North** or choose **Switching to Harbor** under **What**. Members who were chosen have it in their own history too.

## Look where you are

The same lines are on the page of what they are about.

- **A member** has them under **History**, with what is planned.
- **A membership** that has ended or is frozen says at the top who did it.
- **A user** under **Settings** shows who gave each role and when, what changed about their access, and what they did.
- **A role, an API key and a class** each have their own history.

## Who may see it

Someone who can **See activity** sees all of it for their clubs. Everybody else sees the history of the members and memberships they can open, without what is about health, documents or the access of other staff.

Nobody can change or delete a line, not even the owner. When a person has to be erased by law, the line stays and their name is gone.

## What else is written down

- **Looks at what is sensitive**, such as an export or a file of members. The same look again within the hour is one line.
- **What was refused.** When somebody tries what they are not allowed to do, there is a line with how often.

If Harbor ever changes something and writes nothing down, **Activity** and **Updates** say so in red. Report it with the name of the route that is shown there.

## Take it with you

**Download these lines** gives you exactly the lines the filters show, for a spreadsheet. The [API](../api.md) answers the same questions at `GET /v1/audit-log`, and [an event](../events.md) goes out for each change of access.
