# 15. Content

Harbor has its own content system. Everything a club sells, the rules for selling it and what it says are records of the same sort, written on the same screens and changed in the same way. No outside content service is needed, and none is used.

## A record and its kind

A kind is a row that lists its fields: their type, their words, which are needed and when they are shown. The form, the checks, the preview, the comparison of versions and the API all come from that list. A new field or a new kind is a database change of a few lines, and no new screen.

Field types are text, long text, running text, number, percent, money, date, time, choice, several choices, yes or no, words, a link to a record, links, clubs, an image, images and lines.

Running text is a small set of blocks: paragraphs, headings, lists, quotes, images and lines, with bold, italic and links. It is stored as data and never as HTML.

## What is written elsewhere

Papers and messages are no content. What people sign is written under **Members**, **Signatures**, and what is sent to them under **Members**, **Messages**, each with its own versions and rules.

Four kinds, `document`, `form`, `requirement` and `message`, are marked `ended`. Their entries, versions and drafts are kept and can be read. Nobody can add, change or publish one, and the refusal says where it is written now. They are in no list unless it is asked for by `kind`, and `GET /v1/published` leaves them out. A club that has such entries finds a link to them under Documents and under Messages.

The same holds for `debt_policy`, `account_map`, `booking_policy` and `fee`. What happens when somebody owes, the accounts and the tax are set under **Billing**, **Setup**, and booking rules under **Schedule**, **Set up**. Nothing follows a fee that was published here.

## How a change goes live

1. **Draft.** A record has at most one. Members see nothing of it. A save sends only what changed and the version of the draft it was based on. When somebody else saved first the answer is `412`, and the screen puts both changes together, or shows both where two people changed the same field.
2. **Preview.** What a member would see and pay for a chosen club, person and day, with what they pay now beside it. It counts what is typed and not saved yet, and changes nothing.
3. **A second person.** Plans, prices, offers and rules need one. The approval keeps a copy of exactly what was approved, so a later edit needs a new one. Nobody can approve something they wrote any part of. Club details need nobody.
4. **Check.** Everything needed is filled in. What it points at is published, or goes out with it. Everything sold has a price at each of its clubs. Amounts are in the club's currency. No two prices answer for the same days. Whoever publishes covers all its clubs. Whatever is wrong names the record to open.
5. **Version.** It carries who wrote it, who approved it, who published it and when. The database refuses to change it, and refuses one that was not approved.
6. **In effect.** From its date, at midnight in each club's own time zone. Every read compares the dates, so nothing has to run at midnight for a price to be right. An event follows for each club.

A version whose day has not come can be called off. An earlier version can be brought back: it becomes a new draft, and publishing it makes a new version. Taking a record away is a version too, and whoever holds the plan keeps it.

## Releases

Drafts can be put in a release with a name and a day. They are checked as if all of them had gone out, and go out together or not at all. The calendar shows what starts and ends between two days, and which releases are planned.

## Who did what

Asking for a review, approving, sending back, publishing, taking away, calling off and bringing back each have a name of their own in the audit log, written together with the change. An entry has the amount of a price, the club when it is for one only, the reason somebody gave, and the release it went out with and how many went with it.

## Reading it from the rest of Harbor

The module `catalog` answers what a plan costs somebody at a club on a day, what it lets them do, and which policy holds. It reads only versions in effect. Each answer names its version, so a membership or an invoice can store what it was made under.

When several records fit, the more particular one wins: one that names the product, then one that names the club, then a price with dates, then the newest. Of the offers a person qualifies for, the cheapest allowed way is taken, and an offer never raises a price.

## Images

A JPEG, PNG, WebP or GIF of up to 15 MB. It is recognised by what is in it and not by its name, turned the right way up and made into web sizes. The original is not kept, and what the camera wrote into it, such as the place, goes with it. An image needs a sentence that says what it shows.

## Limits today

- A club with one member of staff cannot publish a price, because there is nobody to approve it.
- Imports and exports carry plans and none of the other kinds. An import writes [draft prices](05-moving-your-data.md#prices-for-new-members) from what members pay.
- Offers for a company wait for companies on a person's record.

## Somebody who works for some clubs

A role can be for some clubs only. For records that means:

| The record is for | They |
| --- | --- |
| Only clubs they cover | Read, write, approve and publish it, as far as their role goes |
| Every club, or one more than they cover | Read it, with its drafts. They cannot begin a change, approve, publish, call off or bring back |
| Only other clubs | Do not see it. The answer is the same `404` as for an id that does not exist |

- A new record starts with the clubs they cover. They cannot make it for more.
- A refusal says nothing about other clubs. It is the same whether or not another club has such a record, and the check before publishing names only records they see.
- What counts is every club the record is for now, in versions still to come and in its draft. So nobody at one club takes a record away from another by narrowing a draft.
- A release shows them the parts for their clubs. Its name, its day and publishing it take somebody who covers everything in it. They can put in and take out their own.
- Images are shared by every club. Anybody who writes can add one. Changing what an image says it shows takes `content.write` at every club, because it changes everywhere at once.
- What points at a record comes with it: what it says now, what it will say, from when, and by name who can approve that. A key is not told the names.
- Prices, member counts and what is missing are those of their clubs.

## Where a plan works

A plan is good at the club people joined at. What a purchase allows says at which other clubs it lets them in, and "Only at the club they joined" keeps it to one. Staff at each of those clubs find the member for as long as the membership runs. Where a plan is sold says nothing about where it works.
